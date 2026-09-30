//! Fixtures for static map-scene preparation: placement order, spawn
//! visibility, terrain group selection and world-clock band edges.
//!
//! Every archive here is synthesised in memory. No game bytes are copied into
//! the repository; the two real-asset tests skip with a printed reason.
use lycoris_render::{
    map_scene::{
        self, BackgroundColour, GroupKind, GroupSelection, MapSceneOptions, MapSlots,
        ScriptVisibility,
    },
    scene::{BuildOptions, RENDER_VISIBILITY_GATE},
};
use std::io;

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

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

fn put_bytes(data: &mut [u8], at: usize, value: &[u8]) -> io::Result<()> {
    data.get_mut(at..at + value.len())
        .ok_or_else(|| other("fixture bytes out of range"))?
        .copy_from_slice(value);
    Ok(())
}

// ---------------------------------------------------------------------------
// One FPS mesh: one opaque, textured, own-state record with a single triangle.
// ---------------------------------------------------------------------------

const RECORD_STRIDE: usize = 0x400;
const POSITION_PACKET: usize = 0x140;

fn build_mesh(records: usize) -> io::Result<Vec<u8>> {
    let payload = 0x70 + RECORD_STRIDE * records.max(1);
    let mut data = vec![0u8; payload];
    put_bytes(&mut data, 0, b"FPS\0")?;
    put_u32(
        &mut data,
        4,
        u32::try_from(payload - 16).map_err(io::Error::other)?,
    )?;
    put_u32(
        &mut data,
        0x44,
        u32::try_from(records).map_err(io::Error::other)?,
    )?;
    for index in 0..records {
        let at = 0x70 + index * RECORD_STRIDE;
        put_u16(
            &mut data,
            at + 4,
            u16::try_from(RECORD_STRIDE).map_err(io::Error::other)?,
        )?;
        // Geometry `+0x14` bit 0: this record uploads its own draw record.
        put_u16(&mut data, at + 0x14, 1)?;
        put_u16(
            &mut data,
            at + 0x18,
            u16::try_from(POSITION_PACKET + 4).map_err(io::Error::other)?,
        )?;
        // PRE with PRIM 0x015: TRISTRIP + TME, ABE clear, so the record is
        // opaque and the bucket comes from the node and the FPS header alone.
        put_u64(&mut data, at + 0xa0, (1u64 << 46) | (0x015u64 << 47))?;
        put_u32(&mut data, at + 0xc8, 7)?;
        // V3-16 signed positions, unmasked: one triangle.
        put_u32(&mut data, at + POSITION_PACKET, 0x6900_0000 | (3 << 16))?;
        for (vertex, position) in [[0i16, 0, 0], [16, 0, 0], [0, 16, 0]].iter().enumerate() {
            for (axis, value) in position.iter().enumerate() {
                put_u16(
                    &mut data,
                    at + POSITION_PACKET + 4 + vertex * 6 + axis * 2,
                    *value as u16,
                )?;
            }
        }
    }
    Ok(data)
}

/// A `TGIL` segment: the 16-byte chain header plus the exact 0x50-byte payload.
fn build_light(target_node: u32, casts_shadow: bool) -> io::Result<Vec<u8>> {
    let mut data = vec![0u8; 16 + 0x50];
    put_bytes(&mut data, 0, b"TGIL")?;
    put_u32(&mut data, 4, 0x50)?;
    // kind 0 (directional), target node, white at unit intensity.
    put_u32(&mut data, 16 + 4, target_node)?;
    for lane in 0..3 {
        put_u32(&mut data, 16 + 8 + lane * 4, 1.0f32.to_bits())?;
    }
    put_u32(&mut data, 16 + 0x14, 1.0f32.to_bits())?;
    put_bytes(&mut data, 16 + 0x39, &[u8::from(casts_shadow)])?;
    Ok(data)
}

/// A `DNAL` segment with `stride * rows` unfilled samples.
fn build_grid(stride: i32, rows: i32) -> io::Result<Vec<u8>> {
    let samples = usize::try_from(stride).map_err(io::Error::other)?
        * usize::try_from(rows).map_err(io::Error::other)?;
    let payload = 0x20 + samples * 2;
    let mut data = vec![0u8; 16 + payload];
    put_bytes(&mut data, 0, b"DNAL")?;
    put_u32(
        &mut data,
        4,
        u32::try_from(payload).map_err(io::Error::other)?,
    )?;
    put_u32(&mut data, 16, 100)?;
    put_u32(&mut data, 20, 100)?;
    put_u32(&mut data, 24, stride as u32)?;
    put_u32(&mut data, 28, rows as u32)?;
    for index in 0..samples {
        put_u16(&mut data, 16 + 0x20 + index * 2, 0x7fff)?;
    }
    Ok(data)
}

// ---------------------------------------------------------------------------
// One FSS tree.
// ---------------------------------------------------------------------------

const NODE_SIZE: usize = 0xa0;

#[derive(Clone, Default)]
struct NodeSpec {
    name: &'static str,

    category: u8,
    /// 1 for the ordinary SPF branch, 2 for a light.
    node_type: u8,
    parent: Option<usize>,
    render_flags: u32,
    visibility: f32,
    /// Which entry of the fixture's segment table this node references.
    segment: Option<usize>,
    /// Non-zero node `+0x18`: reuse this ordinary SPF node's renderer.
    spf_source: Option<usize>,
    position: [f32; 3],
    unit_transform: bool,
}

fn tree_length(nodes: usize) -> usize {
    let payload = 16 + 4 + 8 + 4 + NODE_SIZE * nodes + 4;
    payload.div_ceil(16) * 16
}

fn build_tree(nodes: &[NodeSpec], offsets: &[usize]) -> io::Result<Vec<u8>> {
    let length = tree_length(nodes.len());
    let mut tree = vec![0u8; length];
    put_bytes(&mut tree, 0, b"FSS\0")?;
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
        u32::try_from(nodes.len()).map_err(io::Error::other)?,
    )?;
    cursor += 12;
    put_u32(&mut tree, cursor, 3)?;
    cursor += 4;
    for (index, node) in nodes.iter().enumerate() {
        let at = cursor + index * NODE_SIZE;
        put_u16(
            &mut tree,
            at,
            u16::try_from(NODE_SIZE).map_err(io::Error::other)?,
        )?;
        put_u16(&mut tree, at + 2, 0x90)?;
        put_u32(
            &mut tree,
            at + 4,
            match node.parent {
                Some(parent) => u32::try_from(parent).map_err(io::Error::other)?,
                None => u32::MAX,
            },
        )?;
        if let Some(segment) = node.segment {
            put_u32(
                &mut tree,
                at + 8,
                u32::try_from(
                    *offsets
                        .get(segment)
                        .ok_or_else(|| other("fixture segment index out of range"))?,
                )
                .map_err(io::Error::other)?,
            )?;
        }
        if let Some(source) = node.spf_source {
            put_u32(
                &mut tree,
                at + 0x18,
                u32::try_from(source).map_err(io::Error::other)?,
            )?;
        }
        put_bytes(&mut tree, at + 0x0e, &[node.category, node.node_type])?;
        put_u32(&mut tree, at + 0x1c, node.render_flags)?;
        put_u32(&mut tree, at + 0x20, node.visibility.to_bits())?;
        for (lane, value) in node.position.iter().enumerate() {
            put_u32(&mut tree, at + 0x34 + lane * 4, value.to_bits())?;
        }
        if node.unit_transform {
            put_u32(&mut tree, at + 0x24 + 12, 1.0f32.to_bits())?;
            for lane in 0..3 {
                put_u32(&mut tree, at + 0x44 + lane * 4, 1.0f32.to_bits())?;
            }
        }
        for (byte, value) in node.name.bytes().enumerate().take(15) {
            put_bytes(&mut tree, at + 0x90 + byte, &[value])?;
        }
    }
    cursor += NODE_SIZE * nodes.len();
    put_u32(&mut tree, cursor, 1)?;
    Ok(tree)
}

/// Concatenate finished segments and patch each header's `next_delta`.
fn assemble(parts: Vec<Vec<u8>>) -> io::Result<Vec<u8>> {
    let mut package = Vec::new();
    let count = parts.len();
    for (index, mut part) in parts.into_iter().enumerate() {
        let next = if index + 1 == count {
            0
        } else {
            u32::try_from(part.len()).map_err(io::Error::other)?
        };
        put_u32(&mut part, 12, next)?;
        package.extend_from_slice(&part);
    }
    Ok(package)
}

/// Package offsets for a run of segment lengths starting at `base`.
fn offsets_of(base: usize, lengths: &[usize]) -> Vec<usize> {
    let mut cursor = base;
    lengths
        .iter()
        .map(|length| {
            let offset = cursor;
            cursor += length;
            offset
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Slot 5: an RLF2 landscape with one group per kind.
// ---------------------------------------------------------------------------

struct GroupSpec {
    /// `flags & 7` selects the kind; `0x8000` is authored-disabled.
    flags: u16,
    id: u8,
    triangles: usize,
}

fn build_landscape(groups: &[GroupSpec]) -> io::Result<Vec<u8>> {
    const VERTICES: usize = 4;
    let body: usize = groups
        .iter()
        .map(|group| 48 + group.triangles * 12)
        .sum::<usize>();
    let vertex_offset = 16 + body;
    let mut data = vec![0u8; vertex_offset + VERTICES * 16];
    put_bytes(&mut data, 0, b"RLF2")?;
    put_bytes(
        &mut data,
        4,
        &[u8::try_from(groups.len()).map_err(io::Error::other)?],
    )?;
    put_u16(
        &mut data,
        6,
        u16::try_from(VERTICES).map_err(io::Error::other)?,
    )?;
    put_u32(
        &mut data,
        8,
        u32::try_from(vertex_offset).map_err(io::Error::other)?,
    )?;
    let mut cursor = 16;
    for group in groups {
        put_u16(&mut data, cursor, group.flags)?;
        put_bytes(&mut data, cursor + 2, &[group.id])?;
        put_u16(
            &mut data,
            cursor + 4,
            u16::try_from(group.triangles).map_err(io::Error::other)?,
        )?;
        // Authored origin at `+0x08`.
        for lane in 0..3 {
            put_u32(&mut data, cursor + 8 + lane * 4, 0.0f32.to_bits())?;
        }
        for triangle in 0..group.triangles {
            let at = cursor + 48 + triangle * 12;
            for lane in 0..4 {
                put_u16(
                    &mut data,
                    at + lane * 2,
                    u16::try_from(lane).map_err(io::Error::other)?,
                )?;
            }
        }
        cursor += 48 + group.triangles * 12;
    }
    Ok(data)
}

// ---------------------------------------------------------------------------
// Slot 2: a one-slot Kods holding one EVD script.
// ---------------------------------------------------------------------------

fn build_script_archive(script: &[u8]) -> io::Result<Vec<u8>> {
    // count 1, four-byte table, shift 0: payload starts at 8 + 1*4 = 12.
    let mut data = vec![0u8; 12];
    put_bytes(&mut data, 0, b"Kods")?;
    put_u32(&mut data, 4, 1)?;
    put_u32(&mut data, 8, 0)?;
    data.extend_from_slice(script);
    Ok(data)
}

/// One `background_visibility` command: mode 1, sixteen name bytes.
fn visibility_command(name: &str, hide: bool, with_children: bool) -> io::Result<Vec<u8>> {
    let mut data = vec![0u8; 4 + 16];
    let argument = u32::from(hide) | (u32::from(with_children) << 1) | (1 << 6);
    put_u32(&mut data, 0, 0x47 | (4 << 8) | (argument << 16))?;
    for (index, byte) in name.bytes().enumerate().take(15) {
        put_bytes(&mut data, 4 + index, &[byte])?;
    }
    Ok(data)
}

fn build_script(commands: &[Vec<u8>], markers: &[u32]) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut marker_offsets = Vec::new();
    for command in commands {
        body.extend_from_slice(command);
    }
    let mut data = vec![0u8; 0x0c];
    put_bytes(&mut data, 0, b"EVD\x01")?;
    data.extend_from_slice(&body);
    for word in markers {
        marker_offsets.push(data.len());
        data.extend_from_slice(&word.to_le_bytes());
        // Each band ends at the next `seek_marker`.
        data.extend_from_slice(&0x0003_000Du32.to_le_bytes());
    }
    data.extend_from_slice(&0x0000_00FFu32.to_le_bytes());
    let table = data.len();
    data.extend_from_slice(&[0u8; 4]);
    put_u16(
        &mut data,
        table,
        u16::try_from(markers.len()).map_err(io::Error::other)?,
    )?;
    for offset in &marker_offsets {
        let word = u32::try_from(offset / 4).map_err(io::Error::other)?;
        data.extend_from_slice(&word.to_le_bytes());
    }
    put_u32(
        &mut data,
        8,
        u32::try_from(table / 4).map_err(io::Error::other)?,
    )?;
    Ok(data)
}

// ---------------------------------------------------------------------------
// Tests.
// ---------------------------------------------------------------------------

/// Two FSS trees in one slot-3 chain take their `model_index` from chain order,
/// and every item of a tree carries its own placement's index.
#[test]
fn placements_take_their_model_index_from_chain_order() -> io::Result<()> {
    let first = build_mesh(2)?;
    let second = build_mesh(1)?;
    let lengths = [tree_length(1), tree_length(1), first.len(), second.len()];
    let offsets = offsets_of(0, &lengths);
    // Segment table indices: 0/1 are the trees, 2/3 the meshes.
    let tree_a = build_tree(
        &[NodeSpec {
            name: "objA",
            category: 0,
            node_type: 1,
            visibility: 1.0,
            segment: Some(2),
            ..NodeSpec::default()
        }],
        &offsets,
    )?;
    let tree_b = build_tree(
        &[NodeSpec {
            name: "objB",
            category: 2,
            node_type: 1,
            visibility: 1.0,
            segment: Some(3),
            ..NodeSpec::default()
        }],
        &offsets,
    )?;
    let package = assemble(vec![tree_a, tree_b, first, second])?;
    let scene = map_scene::prepare(
        &MapSlots {
            map: 0,
            scene: &package,
            terrain: None,
            scripts: None,
        },
        &MapSceneOptions {
            model_index_base: 5,
            ..MapSceneOptions::default()
        },
    )?;
    assert_eq!(scene.placements.len(), 2);
    assert_eq!(scene.placements[0].model_index, 5);
    assert_eq!(scene.placements[1].model_index, 6);
    assert_eq!(scene.placements[0].segment_index, 0);
    assert_eq!(scene.placements[1].segment_index, 1);
    assert_eq!(scene.placements[0].list.len(), 2);
    assert_eq!(scene.placements[1].list.len(), 1);
    assert!(
        scene.placements[0]
            .list
            .items
            .iter()
            .all(|item| item.model_index == 5)
    );
    assert!(
        scene.placements[1]
            .list
            .items
            .iter()
            .all(|item| item.model_index == 6)
    );
    assert_eq!(scene.report.objects_placed, 3);
    assert_eq!(scene.report.nodes_placed, 2);
    assert_eq!(scene.report.background, map_scene::D004_BACKGROUND);
    assert_eq!(scene.report.trees, 2);
    Ok(())
}

/// Node `+0x18` is a renderer-source link, not a draw suppression flag. The
/// source supplies the FPS records and bounds while the instance keeps its own
/// node identity, visibility and hierarchy matrix.
#[test]
fn spf_reference_uses_source_renderer_and_instance_object_state() -> io::Result<()> {
    let mut source_mesh = build_mesh(2)?;
    for (lane, value) in [3.0f32, 4.0, 5.0].iter().enumerate() {
        put_u32(&mut source_mesh, 0x1c + lane * 4, value.to_bits())?;
    }
    put_u32(&mut source_mesh, 0x28, 7.0f32.to_bits())?;
    let decoy_mesh = build_mesh(1)?;
    let lengths = [tree_length(3), source_mesh.len(), decoy_mesh.len()];
    let offsets = offsets_of(0, &lengths);
    let tree = build_tree(
        &[
            NodeSpec {
                name: "root",
                node_type: 9,
                visibility: 1.0,
                unit_transform: true,
                ..NodeSpec::default()
            },
            NodeSpec {
                name: "tree_source",
                node_type: 1,
                parent: Some(0),
                render_flags: RENDER_VISIBILITY_GATE,
                visibility: 0.0,
                segment: Some(1),
                position: [10.0, 0.0, 0.0],
                unit_transform: true,
                ..NodeSpec::default()
            },
            NodeSpec {
                name: "tree_instance",
                node_type: 1,
                parent: Some(0),
                render_flags: RENDER_VISIBILITY_GATE,
                visibility: 1.0,
                segment: Some(2),
                spf_source: Some(1),
                position: [123.0, 0.0, 0.0],
                unit_transform: true,
                ..NodeSpec::default()
            },
        ],
        &offsets,
    )?;
    let package = assemble(vec![tree, source_mesh, decoy_mesh])?;
    let scene = map_scene::prepare(
        &MapSlots {
            map: 0,
            scene: &package,
            terrain: None,
            scripts: None,
        },
        &MapSceneOptions {
            script_visibility: ScriptVisibility::Ignore,
            ..MapSceneOptions::default()
        },
    )?;
    let placement = scene
        .placements
        .first()
        .ok_or_else(|| other("missing SPF-reference placement"))?;
    assert_eq!(placement.list.len(), 2, "source FPS has two records");
    assert!(
        placement.list.items.iter().all(|item| item.node_index == 2),
        "the hidden source does not replace the instance identity"
    );
    assert_eq!(
        placement
            .hidden_at_spawn
            .iter()
            .map(|node| node.node_index)
            .collect::<Vec<_>>(),
        vec![1],
        "visibility remains object-owned"
    );
    let instance = placement
        .visibility_nodes
        .get(2)
        .ok_or_else(|| other("missing instance visibility node"))?;
    assert_eq!(
        instance
            .world
            .ok_or_else(|| other("instance world missing"))?[0][3],
        123.0,
        "the renderer source must not replace the instance transform"
    );
    assert_eq!(instance.local_sphere, Some(([3.0, 4.0, 5.0], 7.0)));
    Ok(())
}

/// The native field is trusted only after node-table validation. Corrupt
/// source graphs are refused instead of indexing arbitrary records or hanging.
#[test]
fn spf_reference_refuses_out_of_range_and_cycles() -> io::Result<()> {
    fn prepare(nodes: &[NodeSpec]) -> io::Result<map_scene::MapScene> {
        let mesh = build_mesh(1)?;
        let offsets = offsets_of(0, &[tree_length(nodes.len()), mesh.len()]);
        let tree = build_tree(nodes, &offsets)?;
        let package = assemble(vec![tree, mesh])?;
        map_scene::prepare(
            &MapSlots {
                map: 0,
                scene: &package,
                terrain: None,
                scripts: None,
            },
            &MapSceneOptions::default(),
        )
    }

    let out_of_range = prepare(&[NodeSpec {
        name: "bad",
        node_type: 1,
        visibility: 1.0,
        segment: Some(1),
        spf_source: Some(9),
        ..NodeSpec::default()
    }])
    .err()
    .ok_or_else(|| other("out-of-range SPF source was accepted"))?;
    assert_eq!(out_of_range.kind(), io::ErrorKind::InvalidData);

    let cycle = prepare(&[
        NodeSpec {
            name: "root",
            node_type: 9,
            visibility: 1.0,
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "cycle_a",
            node_type: 1,
            visibility: 1.0,
            segment: Some(1),
            spf_source: Some(2),
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "cycle_b",
            node_type: 1,
            visibility: 1.0,
            segment: Some(1),
            spf_source: Some(1),
            ..NodeSpec::default()
        },
    ])
    .err()
    .ok_or_else(|| other("cyclic SPF source was accepted"))?;
    assert_eq!(cycle.kind(), io::ErrorKind::InvalidData);
    Ok(())
}

#[test]
fn a_fifth_background_zone_is_refused() -> io::Result<()> {
    let mesh = build_mesh(1)?;
    let offsets = offsets_of(0, &[tree_length(1), mesh.len()]);
    let tree = build_tree(
        &[NodeSpec {
            name: "obj",
            node_type: 1,
            visibility: 1.0,
            segment: Some(1),
            ..NodeSpec::default()
        }],
        &offsets,
    )?;
    let package = assemble(vec![tree, mesh])?;
    let error = map_scene::prepare(
        &MapSlots {
            map: 0,
            scene: &package,
            terrain: None,
            scripts: None,
        },
        &MapSceneOptions {
            zone: map_scene::ZONE_COUNT,
            ..MapSceneOptions::default()
        },
    )
    .err()
    .ok_or_else(|| other("a fifth zone was accepted"))?;
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    Ok(())
}

#[test]
fn spawn_visibility_comes_from_the_file_and_the_entry_script() -> io::Result<()> {
    let meshes: Vec<Vec<u8>> = (0..4).map(|_| build_mesh(1)).collect::<io::Result<_>>()?;
    let mut lengths = vec![tree_length(4)];
    lengths.extend(meshes.iter().map(Vec::len));
    let offsets = offsets_of(0, &lengths);
    let nodes = [
        NodeSpec {
            name: "visible",
            node_type: 1,
            visibility: 1.0,
            segment: Some(1),
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "authored",
            node_type: 1,
            render_flags: RENDER_VISIBILITY_GATE,
            visibility: 0.0,
            segment: Some(2),
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "wall01",
            node_type: 1,
            visibility: 1.0,
            segment: Some(3),
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "wall01_child",
            node_type: 1,
            parent: Some(2),
            visibility: 1.0,
            segment: Some(4),
            ..NodeSpec::default()
        },
    ];
    let tree = build_tree(&nodes, &offsets)?;
    let mut parts = vec![tree];
    parts.extend(meshes);
    let package = assemble(parts)?;
    let script = build_script(&[visibility_command("wall", true, true)?], &[])?;
    let archive = build_script_archive(&script)?;

    let scene = map_scene::prepare(
        &MapSlots {
            map: 0,
            scene: &package,
            terrain: None,
            scripts: Some(&archive),
        },
        &MapSceneOptions::default(),
    )?;
    let placement = scene
        .placements
        .first()
        .ok_or_else(|| other("no placement"))?;
    assert_eq!(
        placement
            .hidden_at_spawn
            .iter()
            .map(|node| node.node_index)
            .collect::<Vec<_>>(),
        vec![1]
    );
    // `wall01` and its child; the prefix match is the engine's `StrnCmp`.
    assert_eq!(
        placement
            .hidden_by_script
            .iter()
            .map(|node| node.node_index)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(placement.list.len(), 1);
    assert_eq!(placement.list.items[0].name.as_deref(), Some("visible#0"));
    assert_eq!(scene.report.hidden_at_spawn, 1);
    assert_eq!(scene.report.hidden_by_script, 2);
    assert_eq!(scene.report.objects_hidden(), 3);

    // Ignoring the script leaves the whole wall in place.
    let plain = map_scene::prepare(
        &MapSlots {
            map: 0,
            scene: &package,
            terrain: None,
            scripts: Some(&archive),
        },
        &MapSceneOptions {
            script_visibility: ScriptVisibility::Ignore,
            ..MapSceneOptions::default()
        },
    )?;
    assert_eq!(plain.report.objects_placed, 3);
    assert_eq!(plain.report.hidden_by_script, 0);
    Ok(())
}

#[test]
fn terrain_group_selection_and_attachment_are_explicit() -> io::Result<()> {
    let mesh = build_mesh(1)?;
    let offsets = offsets_of(0, &[tree_length(2), mesh.len()]);
    let tree = build_tree(
        &[
            NodeSpec {
                name: "RLF_Normal07",
                node_type: 1,
                visibility: 1.0,
                segment: Some(1),
                ..NodeSpec::default()
            },
            NodeSpec {
                name: "unrelated",
                node_type: 1,
                visibility: 1.0,
                segment: Some(1),
                ..NodeSpec::default()
            },
        ],
        &offsets,
    )?;
    let package = assemble(vec![tree, mesh])?;
    let landscape = build_landscape(&[
        GroupSpec {
            flags: 0,
            id: 7,
            triangles: 2,
        },
        GroupSpec {
            flags: 1,
            id: 3,
            triangles: 1,
        },
        GroupSpec {
            flags: 2 | 0x8000,
            id: 0,
            triangles: 1,
        },
        GroupSpec {
            flags: 3,
            id: 12,
            triangles: 4,
        },
    ])?;
    let slots = MapSlots {
        map: 0,
        scene: &package,
        terrain: Some(&landscape),
        scripts: None,
    };

    let all = map_scene::prepare(&slots, &MapSceneOptions::default())?;
    assert_eq!(all.terrain.len(), 4);
    assert_eq!(all.report.terrain_groups_selected, 4);
    assert_eq!(all.report.terrain_triangles, 8);
    let normal = all
        .terrain
        .first()
        .ok_or_else(|| other("no terrain group"))?;
    assert_eq!(normal.kind, Some(GroupKind::Normal));
    let attachment = normal
        .attachment
        .as_ref()
        .ok_or_else(|| other("RLF_Normal07 did not bind"))?;
    assert_eq!(attachment.node_index, 0);
    assert_eq!(attachment.name.as_deref(), Some("RLF_Normal07"));
    assert!(!attachment.disabled);
    assert_eq!(attachment.visibility, 1.0);
    // Kind 2 is authored-disabled and no `RLF_Camera00` exists, so it binds to
    // nothing and keeps its own flag.
    assert!(all.terrain[2].disabled);
    assert!(all.terrain[2].attachment.is_none());
    assert_eq!(all.report.terrain_attached, 1);

    let ground_only = map_scene::prepare(
        &slots,
        &MapSceneOptions {
            groups: GroupSelection::none().with(GroupKind::Normal),
            ..MapSceneOptions::default()
        },
    )?;
    // Every group is still reported; only the selection changes.
    assert_eq!(ground_only.terrain.len(), 4);
    assert_eq!(ground_only.report.terrain_groups_selected, 1);
    assert_eq!(
        ground_only
            .terrain
            .iter()
            .filter(|record| record.selected)
            .map(|record| record.group)
            .collect::<Vec<_>>(),
        vec![0]
    );
    assert_eq!(ground_only.report.selected_groups, vec![GroupKind::Normal]);
    Ok(())
}

/// `band_at_day_frame` recovers the integer tick with `round(frame * 43563)`.
/// Without it an exact band edge lands just below itself: 18:24 comes back as
/// 66,239.99999999999 and the previous band wins.
#[test]
fn day_schedule_band_edges_need_the_rounded_tick() -> io::Result<()> {
    let mesh = build_mesh(1)?;
    let offsets = offsets_of(0, &[tree_length(1), mesh.len()]);
    let tree = build_tree(
        &[NodeSpec {
            name: "obj",
            node_type: 1,
            visibility: 1.0,
            segment: Some(1),
            ..NodeSpec::default()
        }],
        &offsets,
    )?;
    let package = assemble(vec![tree, mesh])?;
    // Marker words are opcode 0xF0 with the key in bits 8..27: midnight,
    // 06:24 and 18:24, the shape map 740's reference script has.
    let seconds = [0u32, 23_040, 66_240];
    let markers: Vec<u32> = seconds.iter().map(|second| (second << 8) | 0xf0).collect();
    let script = build_script(&[], &markers)?;
    let archive = build_script_archive(&script)?;
    let prepare = |day_frame: f64| -> io::Result<Option<u32>> {
        let scene = map_scene::prepare(
            &MapSlots {
                map: 0,
                scene: &package,
                terrain: None,
                scripts: Some(&archive),
            },
            &MapSceneOptions {
                day_frame,
                ..MapSceneOptions::default()
            },
        )?;
        assert_eq!(scene.report.schedules, 1);
        assert_eq!(scene.report.schedule_bands, 3);
        Ok(scene.report.selected_band_second)
    };

    for second in seconds {
        let frame = f64::from(second) * 60.0 / map_scene::DAY_FRAME_TICKS;
        assert_eq!(prepare(frame)?, Some(second), "band edge {second}");
    }
    // The reason the rounding exists: the naive inverse of 18:24 is below it.
    let dusk = 66_240.0f64 * 60.0 / map_scene::DAY_FRAME_TICKS;
    assert!(dusk * map_scene::DAY_FRAME_TICKS / 60.0 < 66_240.0);
    assert_eq!(map_scene::day_frame_second(dusk), 66_240.0);

    // Between edges, and wrapping past a whole day.
    assert_eq!(prepare(1.0)?, Some(0));
    assert_eq!(prepare(50.0)?, Some(23_040));
    assert_eq!(prepare(119.9)?, Some(66_240));
    assert_eq!(prepare(dusk + map_scene::DAY_FRAMES)?, Some(66_240));
    Ok(())
}

/// A Kods member can end between words or contain a marker beyond its extent. parse_slice trims the
/// trailing bytes and reports the marker while retaining valid script entries.
#[test]
fn a_padded_script_slice_with_a_stray_marker_still_prepares() -> io::Result<()> {
    let meshes: Vec<Vec<u8>> = (0..2).map(|_| build_mesh(1)).collect::<io::Result<_>>()?;
    let mut lengths = vec![tree_length(2)];
    lengths.extend(meshes.iter().map(Vec::len));
    let offsets = offsets_of(0, &lengths);
    let tree = build_tree(
        &[
            NodeSpec {
                name: "visible",
                node_type: 1,
                visibility: 1.0,
                segment: Some(1),
                ..NodeSpec::default()
            },
            NodeSpec {
                name: "wall01",
                node_type: 1,
                visibility: 1.0,
                segment: Some(2),
                ..NodeSpec::default()
            },
        ],
        &offsets,
    )?;
    let mut parts = vec![tree];
    parts.extend(meshes);
    let package = assemble(parts)?;

    let seconds = [0u32, 23_040];
    let markers: Vec<u32> = seconds.iter().map(|second| (second << 8) | 0xf0).collect();
    let mut script = build_script(&[visibility_command("wall01", true, false)?], &markers)?;
    // One extra table entry whose word addresses far past the slice. The
    // engine forms that pointer and dereferences it; this build lists it.
    let table = usize::try_from(u32::from_le_bytes(
        script
            .get(8..12)
            .ok_or_else(|| other("script has no table word"))?
            .try_into()
            .map_err(io::Error::other)?,
    ))
    .map_err(io::Error::other)?
        * 4;
    let count = u16::from_le_bytes(
        script
            .get(table..table + 2)
            .ok_or_else(|| other("script has no marker count"))?
            .try_into()
            .map_err(io::Error::other)?,
    );
    put_u16(&mut script, table, count + 1)?;
    script.extend_from_slice(&0x0000_dead_u32.to_le_bytes());

    // Three padding bytes on the end of the member, as a Kods gap can leave.
    let mut archive = build_script_archive(&script)?;
    archive.extend_from_slice(&[0xab, 0xab, 0xab]);
    assert!(!(archive.len() - 12).is_multiple_of(4));

    let scene = map_scene::prepare(
        &MapSlots {
            map: 0,
            scene: &package,
            terrain: None,
            scripts: Some(&archive),
        },
        &MapSceneOptions::default(),
    )?;
    // The stray entry is one named diagnostic, not a failure and not silence.
    let named: Vec<&str> = scene
        .report
        .unsupported
        .iter()
        .filter(|entry| entry.stage == "scripts")
        .map(|entry| entry.reason.as_str())
        .collect();
    assert_eq!(named.len(), 1, "{named:?}");
    assert!(named[0].contains("0x0000dead"), "{named:?}");
    assert!(named[0].contains("outside"), "{named:?}");

    // The commands and the two real markers are read exactly as they would be
    // without the padding: trimming can only ever drop a partial word.
    assert_eq!(scene.report.hidden_by_script, 1);
    assert_eq!(scene.report.objects_placed, 1);
    assert_eq!(scene.report.schedules, 1);
    assert_eq!(scene.report.schedule_bands, 2);
    assert_eq!(scene.report.selected_band_second, Some(0));
    Ok(())
}

/// Authored lights bind per FSS node order, in the tree that owns them, with no
/// evaluation: the record is exposed as authored.
#[test]
fn authored_lights_bind_in_node_order() -> io::Result<()> {
    let mesh = build_mesh(1)?;
    let shadow = build_light(0, true)?;
    let plain = build_light(0, false)?;
    let grid = build_grid(4, 3)?;
    let offsets = offsets_of(
        0,
        &[
            tree_length(3),
            mesh.len(),
            shadow.len(),
            plain.len(),
            grid.len(),
        ],
    );
    let tree = build_tree(
        &[
            NodeSpec {
                name: "obj",
                node_type: 1,
                visibility: 1.0,
                segment: Some(1),
                ..NodeSpec::default()
            },
            NodeSpec {
                name: "WLD_TL01",
                node_type: 2,
                segment: Some(2),
                ..NodeSpec::default()
            },
            NodeSpec {
                name: "Omni_c01",
                node_type: 2,
                segment: Some(3),
                ..NodeSpec::default()
            },
        ],
        &offsets,
    )?;
    let package = assemble(vec![tree, mesh, shadow, plain, grid])?;
    let scene = map_scene::prepare(
        &MapSlots {
            map: 0,
            scene: &package,
            terrain: None,
            scripts: None,
        },
        &MapSceneOptions::default(),
    )?;
    let placement = scene
        .placements
        .first()
        .ok_or_else(|| other("no placement"))?;
    assert_eq!(
        placement
            .lights
            .iter()
            .map(|light| (light.node_index, light.name.as_deref()))
            .collect::<Vec<_>>(),
        vec![(1, Some("WLD_TL01")), (2, Some("Omni_c01"))]
    );
    assert!(placement.lights[0].record.casts_shadow != 0);
    assert!(placement.lights[1].record.casts_shadow == 0);
    assert_eq!(placement.lights[0].target_node, None);
    assert_eq!(scene.report.lights, 2);
    assert_eq!(scene.report.shadow_lights, 1);
    // The DNAL grid of the same chain is a terrain record too.
    assert_eq!(scene.report.height_grids, 1);
    assert_eq!(scene.report.height_samples, 12);
    Ok(())
}

/// `RS_BACKGROUND` is the pixel stage's clear colour, carried so a report says
/// what it was prepared under. It selects no geometry.
#[test]
fn the_background_colour_changes_nothing_but_the_report() -> io::Result<()> {
    let mesh = build_mesh(1)?;
    let offsets = offsets_of(0, &[tree_length(1), mesh.len()]);
    let tree = build_tree(
        &[NodeSpec {
            name: "obj",
            node_type: 1,
            visibility: 1.0,
            segment: Some(1),
            ..NodeSpec::default()
        }],
        &offsets,
    )?;
    let package = assemble(vec![tree, mesh])?;
    let slots = MapSlots {
        map: 0,
        scene: &package,
        terrain: None,
        scripts: None,
    };
    let pinned = map_scene::prepare(&slots, &MapSceneOptions::default())?;
    let grey = map_scene::prepare(
        &slots,
        &MapSceneOptions {
            background: BackgroundColour {
                rgb: [194, 194, 192],
            },
            ..MapSceneOptions::default()
        },
    )?;
    assert_eq!(pinned.report.background, [33, 36, 43]);
    assert_eq!(grey.report.background, [194, 194, 192]);
    assert_eq!(pinned.report.objects_placed, grey.report.objects_placed);
    Ok(())
}

/// Real-asset coverage. Skips with a printed reason when `LYCORIS_GAME_PATH` is
/// unset or the source is absent; no game bytes are copied into the repository.
///
/// Map 1 (disk 207) is the `render_baseline.json` map entry, whose 692-item
/// structural draw list the scene-preparation check already matches item for
/// item. Map 6 (disk 212) is not in the baseline; its three authored lights are
/// the `map6-authored-lights.json` record, and its entry script's single
/// `EVA_kabe01` hide is the prefix case `test_script_visibility_prefix_map6`
/// pinned.
#[test]
fn map_one_and_map_six_prepare_their_recorded_static_scenes() -> io::Result<()> {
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
    let load = |map: u32, options: &MapSceneOptions| -> io::Result<map_scene::MapScene> {
        let archive =
            lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)?
                .ok_or_else(|| other("map archive absent"))?;
        map_scene::prepare_archive(&archive, limit, options)
    };

    // Map 1: one scene tree, and the baseline's item count for `207/3~0`.
    let nuevo = load(1, &MapSceneOptions::default())?;
    assert_eq!(nuevo.report.trees, 1);
    let authored = load(
        1,
        &MapSceneOptions {
            script_visibility: ScriptVisibility::Ignore,
            ..MapSceneOptions::default()
        },
    )?;
    assert_eq!(
        authored.report.objects_placed, 809,
        "ENG create tree retains the 117 reused-SPF instances as well as the 692 original instances"
    );
    assert!(nuevo.report.objects_placed <= authored.report.objects_placed);
    assert!(nuevo.report.terrain_groups > 0);

    // Map 6: three authored lights, two of them casters, and one entry-script
    // hide that matches `EVA_kabe01` as a prefix and takes its children.
    let map6 = load(6, &MapSceneOptions::default())?;
    assert_eq!(map6.report.lights, 3);
    assert_eq!(map6.report.shadow_lights, 2);
    let names: Vec<Option<&str>> = map6
        .placements
        .iter()
        .flat_map(|placement| placement.lights.iter())
        .map(|light| light.name.as_deref())
        .collect();
    assert_eq!(
        names,
        vec![Some("spot_stove01"), Some("WLD_TL01"), Some("Omni_c01")]
    );
    let hidden: Vec<&str> = map6
        .placements
        .iter()
        .flat_map(|placement| placement.hidden_by_script.iter())
        .filter_map(|node| node.name.as_deref())
        .collect();
    assert!(
        hidden.iter().any(|name| name.starts_with("EVA_kabe01")),
        "map 6's entry script hides EVA_kabe01; hid {hidden:?}"
    );
    let plain = load(
        6,
        &MapSceneOptions {
            script_visibility: ScriptVisibility::Ignore,
            ..MapSceneOptions::default()
        },
    )?;
    assert!(plain.report.objects_placed > map6.report.objects_placed);
    assert_eq!(plain.report.hidden_by_script, 0);
    Ok(())
}

fn scale_flag_package(kind_words: &[u32]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&2u32.to_le_bytes()); // tree header
    body.extend_from_slice(&0u32.to_le_bytes()); // flags: no names
    body.extend_from_slice(&0u32.to_le_bytes()); // node count
    for word in kind_words {
        body.extend_from_slice(&lycoris_render::ambient::OPCODE.to_le_bytes());
        let mut record = vec![0u8; lycoris_render::ambient::RECORD_BYTES];
        record[0x1c..0x20].copy_from_slice(&word.to_le_bytes());
        body.extend_from_slice(&record);
    }
    body.extend_from_slice(&1u32.to_le_bytes()); // end of stream
    let mut package = Vec::new();
    package.extend_from_slice(b"FSS\0");
    package.extend_from_slice(&u32::try_from(body.len()).unwrap_or(0).to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&body);
    package
}

#[test]
fn the_scale_flag_mode_comes_from_the_packages_own_opcode_four_record() -> io::Result<()> {
    use lycoris_assets::transform::ScaleFlagMode;
    let limits = map_scene::MapSceneLimits::default();
    let mode = |kinds: &[u32]| -> io::Result<ScaleFlagMode> {
        let package = scale_flag_package(kinds);
        let segments = lycoris_formats::chain::segments(&package, 16)?;
        map_scene::package_scale_flag_mode(&segments, &limits)
    };
    assert_eq!(mode(&[])?, ScaleFlagMode::ForceInherit);
    assert_eq!(mode(&[0x0000_000b])?, ScaleFlagMode::ForceInherit);
    assert_eq!(mode(&[0x0000_010b])?, ScaleFlagMode::Authored);
    // The handler only ever stores 1 into `+0x9E`; nothing clears it, so a
    // later record with `+0x1D == 0` cannot undo an earlier one.
    assert_eq!(mode(&[0x0000_010b, 0x0000_000b])?, ScaleFlagMode::Authored);

    assert_eq!(mode(&[0x0000_020b])?, ScaleFlagMode::ForceInherit);
    Ok(())
}

/// The policy is reported, and `ForceInherit` overrides the archive's reading
/// so a capture pair can measure what the rule costs.
#[test]
fn the_report_states_which_scale_flag_reading_produced_it() -> io::Result<()> {
    let archive = scale_flag_package(&[0x0000_010b]);
    let slots = MapSlots {
        map: 6,
        scene: &archive,
        terrain: None,
        scripts: None,
    };
    let engine = map_scene::prepare(&slots, &MapSceneOptions::default())?;
    assert!(engine.report.authored_scale_flags);
    assert_eq!(
        engine.report.scale_flags,
        map_scene::ScaleFlagPolicy::Archive
    );
    assert_eq!(
        engine.report.scale_flag_mode(),
        lycoris_assets::transform::ScaleFlagMode::Authored
    );
    let forced = map_scene::prepare(
        &slots,
        &MapSceneOptions {
            scale_flags: map_scene::ScaleFlagPolicy::ForceInherit,
            ..MapSceneOptions::default()
        },
    )?;
    // The archive's own byte is still reported; only the reading changes.
    assert!(forced.report.authored_scale_flags);
    assert_eq!(
        forced.report.scale_flag_mode(),
        lycoris_assets::transform::ScaleFlagMode::ForceInherit
    );
    // Scale flags move matrices, not draw lists: the item count is identical.
    assert_eq!(engine.report.objects_placed, forced.report.objects_placed);

    let cleared = scale_flag_package(&[0x0000_000b]);
    let plain = map_scene::prepare(
        &MapSlots {
            map: 6,
            scene: &cleared,
            terrain: None,
            scripts: None,
        },
        &MapSceneOptions::default(),
    )?;
    assert!(!plain.report.authored_scale_flags);
    assert_eq!(
        plain.report.scale_flag_mode(),
        lycoris_assets::transform::ScaleFlagMode::ForceInherit
    );
    Ok(())
}

#[test]
fn real_packages_carry_the_scale_flag_byte_their_records_declare() -> io::Result<()> {
    use lycoris_assets::transform::{self, ScaleFlagMode};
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
    let limits = map_scene::MapSceneLimits::default();

    // Map 6, disk 212: the wave-4 capture's receiver.
    let archive = lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), 6, limit)?
        .ok_or_else(|| other("map 6 archive absent"))?;
    let scene = map_scene::prepare_archive(&archive, limit, &MapSceneOptions::default())?;
    assert!(
        scene.report.authored_scale_flags,
        "map 6's opcode-4 record sets scene asset handler+0x9E"
    );
    assert_eq!(scene.report.scale_flag_mode(), ScaleFlagMode::Authored);

    // And the rule changes no map matrix, on either map, because no parented
    // node has all three `0x1C0` bits clear.
    for map in [1u32, 6] {
        let archive =
            lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)?
                .ok_or_else(|| other("map archive absent"))?;
        let chain = archive
            .decode_attachment(map_scene::SCENE_SLOT, limit)?
            .ok_or_else(|| other("map archive has no slot 3"))?;
        let segments = lycoris_formats::chain::segments(&chain, limits.segments)?;
        assert_eq!(
            map_scene::package_scale_flag_mode(&segments, &limits)?,
            ScaleFlagMode::Authored
        );
        let root = transform::translated_root([0.; 3])?;
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = lycoris_formats::ssf::parse(segment, limits.nodes, limits.commands)?;
            let hierarchy = tree.hierarchy()?;
            for (index, node) in tree.nodes.iter().enumerate() {
                if hierarchy.parents[index].is_some() {
                    assert_ne!(
                        node.authored_render_flags()? & 0x01c0,
                        0,
                        "map {map} node {index} would move under the authored reading"
                    );
                }
            }
            let authored = transform::evaluate_tree(&tree, root, ScaleFlagMode::Authored, 65536)?;
            let forced = transform::evaluate_tree(&tree, root, ScaleFlagMode::ForceInherit, 65536)?;
            for (a, f) in authored.iter().zip(&forced) {
                match (a, f) {
                    (Some(a), Some(f)) => assert_eq!(a.world, f.world),
                    (None, None) => {}
                    _ => return Err(other("hierarchy resolution differs between modes")),
                }
            }
        }
    }

    // Character packages carry the same attribute byte.
    for address in ["1209#0.1/1~0", "1585#0.1/1~0"] {
        let mut vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), limit);
        let parsed: lycoris_formats::vfs::Address = address
            .parse()
            .map_err(|_| other("character package address"))?;
        let bytes = vfs.read(&parsed)?;
        let segments = lycoris_formats::chain::segments(&bytes, limits.segments)?;
        let seed = lycoris_render::ambient::seed_from_package(&segments, 65536, 65536)?;
        assert_eq!(
            seed.records.len(),
            1,
            "{address} carries one opcode-4 record"
        );
        assert!(
            seed.authored_scale_flags,
            "{address} sets CSsfHandler+0x9E through its own record"
        );
        assert_eq!(
            map_scene::package_scale_flag_mode(&segments, &limits)?,
            ScaleFlagMode::Authored
        );
    }
    Ok(())
}

/// The default build options this module states in every report, unchanged from
/// the D004 reference configuration `scene::BuildOptions` freezes.
#[test]
fn the_default_configuration_is_the_d004_reference() -> io::Result<()> {
    let options = MapSceneOptions::default();
    let build = BuildOptions::default();
    assert!(!options.build.include_shadow && !build.include_shadow);
    assert!(options.build.include_effects);
    assert_eq!(options.build.specified_camera, None);
    assert_eq!(options.build.runtime_bucket, None);
    assert!(!options.build.extend_transparent);
    assert_eq!(options.background.rgb, [33, 36, 43]);
    assert_eq!(options.zone, 0);
    assert_eq!(options.day_frame, 0.0);
    assert_eq!(options.script_visibility, ScriptVisibility::EntryScript);
    assert_eq!(options.groups.selected().len(), 4);
    Ok(())
}

/// Source-backed category-1/type-4 hierarchy coverage for maps 312, 135, 500, 506 and 740. Every
/// FSS tree must evaluate in both scale modes and prepare a static scene.
#[test]
fn the_recorded_category_one_maps_prepare_and_evaluate() -> io::Result<()> {
    use lycoris_assets::transform::{
        NodeMatrices, ScaleFlagMode, composes_hierarchy_matrix, evaluate_tree,
    };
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
    const IDENTITY: [[f32; 4]; 4] = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let options = MapSceneOptions::default();
    let mut seen = 0usize;
    for map in [312u32, 135, 500, 506, 740] {
        let archive =
            lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)?
                .ok_or_else(|| other("map archive absent"))?;
        let scene = map_scene::prepare_archive(&archive, limit, &options)?;
        assert_eq!(scene.report.trees, 1, "map {map} has one scene tree");
        assert!(
            scene.report.objects_placed > 0,
            "map {map} places draw items"
        );
        assert!(
            scene.report.unsupported.is_empty(),
            "map {map} reported {:?}",
            scene.report.unsupported
        );

        let bytes = archive
            .decode_attachment(map_scene::SCENE_SLOT, limit)?
            .ok_or_else(|| other("map has no slot 3 chain"))?;
        let segments = lycoris_formats::chain::segments(&bytes, 65536)?;
        let archive_mode =
            map_scene::package_scale_flag_mode(&segments, &map_scene::MapSceneLimits::default())?;
        assert_eq!(archive_mode, ScaleFlagMode::Authored);
        let mut category_one = 0usize;
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
            for mode in [ScaleFlagMode::ForceInherit, ScaleFlagMode::Authored] {
                let matrices = evaluate_tree(
                    &tree,
                    NodeMatrices {
                        base: IDENTITY,
                        world: IDENTITY,
                    },
                    mode,
                    65536,
                )?;
                for (index, node) in tree.nodes.iter().enumerate() {
                    if composes_hierarchy_matrix(node.category(), node.node_type()) {
                        assert!(
                            matrices[index].is_some(),
                            "map {map} node {index} unresolved in {mode:?}"
                        );
                    }
                }
            }
            category_one += tree
                .nodes
                .iter()
                .filter(|node| (node.category(), node.node_type()) == (1, 4))
                .count();
        }
        assert!(
            category_one > 0,
            "map {map} is one of the recorded category-1/type-4 archives"
        );
        seen += category_one;
    }
    assert!(seen > 0);
    Ok(())
}

#[test]
fn change_bg_zone_hides_only_non_member_zone_nodes() -> io::Result<()> {
    use lycoris_render::map_scene::ZoneSelection;

    let meshes: Vec<Vec<u8>> = (0..3).map(|_| build_mesh(1)).collect::<io::Result<_>>()?;
    let mut lengths = vec![tree_length(3)];
    lengths.extend(meshes.iter().map(Vec::len));
    let offsets = offsets_of(0, &lengths);
    let nodes = [
        NodeSpec {
            name: "Zone1_wall",
            node_type: 1,
            visibility: 1.0,
            segment: Some(1),
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "Zone12_floor",
            node_type: 1,
            visibility: 1.0,
            segment: Some(2),
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "EVA_table01",
            node_type: 1,
            visibility: 1.0,
            segment: Some(3),
            ..NodeSpec::default()
        },
    ];
    let tree = build_tree(&nodes, &offsets)?;
    let mut parts = vec![tree];
    parts.extend(meshes);
    let package = assemble(parts)?;
    let slots = MapSlots {
        map: 0,
        scene: &package,
        terrain: None,
        scripts: None,
    };

    // Unapplied: nothing is hidden, and the census still names both Zone nodes.
    let idle = map_scene::prepare(&slots, &MapSceneOptions::default())?;
    assert_eq!(idle.report.hidden_by_zone, 0);
    assert_eq!(idle.report.zone_nodes, 2);
    assert_eq!(idle.report.objects_placed, 3);
    let placement = idle
        .placements
        .first()
        .ok_or_else(|| other("no placement"))?;
    assert_eq!(
        placement
            .zone_nodes
            .iter()
            .map(|node| (node.node_index, node.name.as_deref()))
            .collect::<Vec<_>>(),
        vec![(0, Some("Zone1_wall")), (1, Some("Zone12_floor"))]
    );

    // Zone 1: both Zone nodes are members, so nothing goes.
    let one = map_scene::prepare(
        &slots,
        &MapSceneOptions {
            zone_selection: ZoneSelection::Zone(1),
            ..MapSceneOptions::default()
        },
    )?;
    assert_eq!(one.report.hidden_by_zone, 0);
    assert_eq!(one.report.objects_placed, 3);

    // Zone 2: `Zone12_floor` still belongs, `Zone1_wall` does not, and the
    // unprefixed node is never touched by this rule.
    let two = map_scene::prepare(
        &slots,
        &MapSceneOptions {
            zone_selection: ZoneSelection::Zone(2),
            ..MapSceneOptions::default()
        },
    )?;
    assert_eq!(two.report.hidden_by_zone, 1);
    assert_eq!(two.report.objects_placed, 2);
    let placement = two
        .placements
        .first()
        .ok_or_else(|| other("no placement"))?;
    assert_eq!(
        placement
            .hidden_by_zone
            .iter()
            .map(|node| (node.node_index, node.name.as_deref()))
            .collect::<Vec<_>>(),
        vec![(0, Some("Zone1_wall"))]
    );
    assert!(
        placement.list.items.iter().all(|item| item.node_index != 0),
        "the hidden zone node still submits records"
    );

    // Zone 3: neither is a member; the unprefixed node survives both.
    let three = map_scene::prepare(
        &slots,
        &MapSceneOptions {
            zone_selection: ZoneSelection::Zone(3),
            ..MapSceneOptions::default()
        },
    )?;
    assert_eq!(three.report.hidden_by_zone, 2);
    assert_eq!(three.report.objects_placed, 1);
    assert_eq!(
        three
            .placements
            .first()
            .ok_or_else(|| other("no placement"))?
            .list
            .items[0]
            .name
            .as_deref(),
        Some("EVA_table01#0")
    );
    Ok(())
}
