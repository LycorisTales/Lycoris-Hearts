//! Sampled frame application: cursor binding, visibility, colour/alpha and node transforms.
//! Synthetic packages cover behavior; configured source/reference data supplies optional
//! integration comparisons.
use lycoris_formats::{chain, fas, ssf};
use lycoris_render::{
    bucket,
    pose::{self, ScenePose},
    scene::{self, BuildOptions, RENDER_VISIBILITY_GATE},
};
use std::io;

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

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

const NODE_SIZE: usize = 0xa0;
const RECORD_STRIDE: usize = 0x400;
const POSITION_PACKET: usize = 0x140;
const COLOUR_PACKET: usize = 0x200;
const MESH_HEADER: usize = 0x70;

/// One SSF mesh node with one opaque, coloured triangle behind it.
#[derive(Clone)]
struct NodeSpec {
    name: &'static str,
    /// SSF `+0x1C`.
    render_flags: u32,
    /// SSF `+0x20`, the authored visibility.
    visibility: f32,
    /// Every vertex's four colour bytes.
    colour: [u8; 4],

    name_hash: Option<u32>,
    /// Non-zero SSF `+0x18`: renderer source node.
    spf_source: Option<usize>,
    position: [f32; 3],
}

impl NodeSpec {
    fn new(name: &'static str, visibility: f32) -> Self {
        Self {
            name,
            render_flags: RENDER_VISIBILITY_GATE,
            visibility,
            colour: [128, 128, 128, 128],
            name_hash: None,
            spf_source: None,
            position: [5.0, 0.0, 0.0],
        }
    }
}

/// One FPS segment: a single record, TRISTRIP + TME with no ABE, so its bucket
/// can only come from the node and the header and its blend is opaque.
fn build_mesh(colour: [u8; 4]) -> io::Result<Vec<u8>> {
    let payload = MESH_HEADER + RECORD_STRIDE;
    let mut data = vec![0u8; payload];
    data.get_mut(..4)
        .ok_or_else(|| other("fixture too small"))?
        .copy_from_slice(b"FPS\0");
    put_u32(
        &mut data,
        4,
        u32::try_from(payload - 16).map_err(io::Error::other)?,
    )?;
    put_u32(&mut data, 0x44, 1)?;
    let at = MESH_HEADER;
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
    // GIFtag with PRE and PRIM 0x015 (TRISTRIP + TME, ABE clear).
    put_u64(&mut data, at + 0xa0, (1u64 << 46) | (0x015u64 << 47))?;
    put_u32(&mut data, at + 0xc8, 7)?;
    // V3-16 signed positions, three vertices.
    put_u32(&mut data, at + POSITION_PACKET, 0x6900_0000 | (3u32 << 16))?;
    for (vertex, position) in [[0i16, 0, 0], [16, 0, 0], [0, 16, 0]].iter().enumerate() {
        for (axis, value) in position.iter().enumerate() {
            put_u16(
                &mut data,
                at + POSITION_PACKET + 4 + vertex * 6 + axis * 2,
                *value as u16,
            )?;
        }
    }
    put_u16(
        &mut data,
        at + 0x1e,
        u16::try_from(COLOUR_PACKET + 4).map_err(io::Error::other)?,
    )?;
    put_u32(&mut data, at + COLOUR_PACKET, 0x6e00_4000 | (3u32 << 16))?;
    for vertex in 0..3usize {
        for (channel, value) in colour.iter().enumerate() {
            *data
                .get_mut(at + COLOUR_PACKET + 4 + vertex * 4 + channel)
                .ok_or_else(|| other("colour packet out of range"))? = *value;
        }
    }
    Ok(data)
}

fn tree_length(nodes: usize) -> usize {
    let payload = 16 + 4 + 8 + 4 + NODE_SIZE * nodes + 4;
    (payload + 15) & !15
}

/// One FSS tree, whose node `+0x08` fields point at the package offsets in
/// `mesh_offsets`.
fn build_tree(nodes: &[NodeSpec], mesh_offsets: &[usize]) -> io::Result<Vec<u8>> {
    let length = tree_length(nodes.len());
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
        put_u32(&mut tree, at + 4, u32::MAX)?;
        put_u32(
            &mut tree,
            at + 8,
            u32::try_from(
                *mesh_offsets
                    .get(index)
                    .ok_or_else(|| other("mesh offset out of range"))?,
            )
            .map_err(io::Error::other)?,
        )?;
        if let Some(source) = node.spf_source {
            put_u32(
                &mut tree,
                at + 0x18,
                u32::try_from(source).map_err(io::Error::other)?,
            )?;
        }

        *tree
            .get_mut(at + 0x0f)
            .ok_or_else(|| other("node record too small"))? = 1;

        put_u32(&mut tree, at + 0x24 + 12, 1.0f32.to_bits())?;
        for (lane, value) in node.position.iter().enumerate() {
            put_u32(&mut tree, at + 0x34 + lane * 4, value.to_bits())?;
        }
        for axis in 0..3 {
            put_u32(&mut tree, at + 0x44 + axis * 4, 1.0f32.to_bits())?;
        }
        put_u32(&mut tree, at + 0x1c, node.render_flags)?;
        put_u32(&mut tree, at + 0x20, node.visibility.to_bits())?;
        put_u32(
            &mut tree,
            at + 0x84,
            node.name_hash
                .unwrap_or_else(|| pose::name_hash(node.name.as_bytes())),
        )?;
        for (byte, value) in node.name.bytes().enumerate().take(15) {
            *tree
                .get_mut(at + 0x90 + byte)
                .ok_or_else(|| other("node name out of range"))? = value;
        }
    }
    cursor += NODE_SIZE * nodes.len();
    put_u32(&mut tree, cursor, 1)?;
    Ok(tree)
}

/// One FSS tree followed by one FPS per node, linked as a package chain.
fn build_package(nodes: &[NodeSpec]) -> io::Result<Vec<u8>> {
    build_trees_package(&[nodes])
}

fn build_trees_package(trees: &[&[NodeSpec]]) -> io::Result<Vec<u8>> {
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut at = 0usize;
    for nodes in trees {
        let tree_at = at;
        at += tree_length(nodes.len());
        let mut mesh_offsets = Vec::new();
        let mut meshes = Vec::new();
        for node in nodes.iter() {
            let mesh = build_mesh(node.colour)?;
            mesh_offsets.push(at);
            at += mesh.len();
            meshes.push(mesh);
        }
        let tree = build_tree(nodes, &mesh_offsets)?;
        if tree.len() != at - tree_at - meshes.iter().map(Vec::len).sum::<usize>() {
            return Err(other("tree length disagrees with its reservation"));
        }
        parts.push(tree);
        parts.extend(meshes);
    }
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

/// One FAS channel with class f/v control-point records.
#[derive(Clone)]
struct ChannelSpec {
    type_id: i16,
    keys: usize,
    body: Vec<u8>,

    slot: u8,

    axis: u8,
    /// Record `+0x0D` == 2 plus a sixteen-byte block before the keys, which is
    /// what `fas::parameter_bytes` gives type ids 30..=36, 62..=64 and 76..=78.
    parameter: Vec<u8>,
}

impl ChannelSpec {
    /// A `FloatLinear` channel: time `+0x00`, value `+0x04`, stride 8.
    fn float(type_id: i16, keys: &[(f32, f32)]) -> Self {
        let mut body = Vec::new();
        for (time, value) in keys {
            body.extend_from_slice(&time.to_le_bytes());
            body.extend_from_slice(&value.to_le_bytes());
        }
        Self {
            type_id,
            keys: keys.len(),
            body,
            slot: 0,
            axis: 0,
            parameter: Vec::new(),
        }
    }

    fn with_morph_target(mut self, target_id: u32) -> Self {
        let mut block = vec![0u8; 16];
        block[..4].copy_from_slice(&target_id.to_le_bytes());
        self.parameter = block;
        self
    }
    /// A `VectorLinear` channel: value xyz `+0x00`, **time `+0x0C`**, stride 16.
    fn vector(type_id: i16, keys: &[(f32, [f32; 3])]) -> Self {
        let mut body = Vec::new();
        for (time, value) in keys {
            for lane in value {
                body.extend_from_slice(&lane.to_le_bytes());
            }
            body.extend_from_slice(&time.to_le_bytes());
        }
        Self {
            type_id,
            keys: keys.len(),
            body,
            slot: 0,
            axis: 0,
            parameter: Vec::new(),
        }
    }
    /// A `QuaternionLinear` channel: time `+0x00`, quaternion `+0x10`,
    /// stride 32.
    fn quaternion(type_id: i16, keys: &[(f32, [f32; 4])]) -> Self {
        let mut body = Vec::new();
        for (time, value) in keys {
            body.extend_from_slice(&time.to_le_bytes());
            body.resize(body.len() + 12, 0);
            for lane in value {
                body.extend_from_slice(&lane.to_le_bytes());
            }
        }
        Self {
            type_id,
            keys: keys.len(),
            body,
            slot: 0,
            axis: 0,
            parameter: Vec::new(),
        }
    }
    fn bytes(&self) -> io::Result<Vec<u8>> {
        let mut record = vec![0u8; 0x10];
        record[2] = self.axis;
        record[3] = self.slot;
        record[4..6].copy_from_slice(&self.type_id.to_le_bytes());
        record[6..8].copy_from_slice(
            &i16::try_from(self.keys)
                .map_err(io::Error::other)?
                .to_le_bytes(),
        );
        if !self.parameter.is_empty() {
            record[0x0d] = 2;
            record.extend_from_slice(&self.parameter);
        }
        record.extend_from_slice(&self.body);
        let size = u32::try_from(record.len()).map_err(io::Error::other)?;
        record[8..12].copy_from_slice(&size.to_le_bytes());
        Ok(record)
    }
}

struct TrackSpec {
    name: &'static str,
    channels: Vec<ChannelSpec>,
}

fn build_animation(tracks: &[TrackSpec]) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut offsets = Vec::new();
    for track in tracks {
        offsets.push(u32::try_from(16 + body.len()).map_err(io::Error::other)?);
        let mut record = vec![0u8; 0x20];
        let name = track.name.as_bytes();
        record
            .get_mut(..name.len().min(16))
            .ok_or_else(|| other("track name out of range"))?
            .copy_from_slice(&name[..name.len().min(16)]);
        record[0x14..0x16].copy_from_slice(
            &i16::try_from(track.channels.len())
                .map_err(io::Error::other)?
                .to_le_bytes(),
        );

        for channel in &track.channels {
            record.extend_from_slice(&channel.bytes()?);
        }
        body.extend_from_slice(&record);
    }
    let mut header = vec![0u8; 0x20];
    header[0..4].copy_from_slice(
        &u32::try_from(offsets.len())
            .map_err(io::Error::other)?
            .to_le_bytes(),
    );
    header[4..8].copy_from_slice(&7u32.to_le_bytes());
    header[8..12].copy_from_slice(&fas::HFAS_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&99.0f32.to_le_bytes());
    for offset in &offsets {
        header.extend_from_slice(&offset.to_le_bytes());
    }
    let mut package = Vec::new();
    let mut previous = 0u32;
    for (index, (magic, payload)) in [(*b"FAS\0", body), (*b"HFAS", header)].iter().enumerate() {
        let length = u32::try_from(payload.len() + 16).map_err(io::Error::other)?;
        let next = if index == 1 { 0 } else { length };
        package.extend_from_slice(magic);
        package.extend_from_slice(
            &u32::try_from(payload.len())
                .map_err(io::Error::other)?
                .to_le_bytes(),
        );
        package.extend_from_slice(&previous.to_le_bytes());
        package.extend_from_slice(&next.to_le_bytes());
        package.extend_from_slice(payload);
        previous = length;
    }
    Ok(package)
}

/// Build one package, sample one animation at one frame, and hand back both the
/// pose and the posed paint list.
fn posed(
    nodes: &[NodeSpec],
    tracks: &[TrackSpec],
    frame: f32,
    options: &BuildOptions,
) -> io::Result<(ScenePose, scene::ScenePreparation)> {
    let package = build_package(nodes)?;
    let segments = chain::segments(&package, 64)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("fixture has no tree"))?;
    let tree = ssf::parse(tree_segment, 64, 64)?;
    let animation_package = build_animation(tracks)?;
    let animation = fas::parse(&animation_package, 64, fas::Limits::default())?
        .ok_or_else(|| other("fixture animation has no HFAS"))?;
    let pose = ScenePose::sample(&tree, tree_segment.offset, &animation, frame, false)?;
    let prepared = scene::build_package_posed(&package, &segments, options, &pose)?;
    Ok((pose, prepared))
}

const POSITION: i16 = 1;

const ROTATION: i16 = 4;

const SCALE: i16 = 8;

const VISIBILITY: i16 = 23;

const COLOUR_RATE: i16 = 37;

const ALPHA_RATE: i16 = 42;

const MORPH: i16 = 62;

/// [`posed`] over a package with several trees, posing the tree at
/// `tree_index`.
fn posed_tree(
    trees: &[&[NodeSpec]],
    tree_index: usize,
    tracks: &[TrackSpec],
    frame: f32,
) -> io::Result<(Vec<u8>, ScenePose)> {
    let package = build_trees_package(trees)?;
    let segments = chain::segments(&package, 64)?;
    let tree_segment = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .nth(tree_index)
        .ok_or_else(|| other("fixture has no such tree"))?;
    let tree = ssf::parse(tree_segment, 64, 64)?;
    let animation_package = build_animation(tracks)?;
    let animation = fas::parse(&animation_package, 64, fas::Limits::default())?
        .ok_or_else(|| other("fixture animation has no HFAS"))?;
    let pose = ScenePose::sample(&tree, tree_segment.offset, &animation, frame, false)?;
    Ok((package, pose))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn actor_sampling_retargets_exact_movebox_while_generic_sampling_keeps_its_lanes() -> io::Result<()>
{
    let names = ["MoveBox", "Hips", "movebox", "MoveBoxExtra"];
    let nodes: Vec<_> = names.iter().map(|name| NodeSpec::new(name, 1.0)).collect();
    let package = build_package(&nodes)?;
    let segments = chain::segments(&package, 64)?;
    let segment = segments
        .first()
        .ok_or_else(|| other("missing fixture tree"))?;
    let tree = ssf::parse(segment, 64, 64)?;
    let tracks: Vec<_> = names
        .iter()
        .map(|name| TrackSpec {
            name,
            channels: vec![
                ChannelSpec::vector(POSITION, &[(0.0, [10.0, 20.0, 30.0])]),
                ChannelSpec::quaternion(ROTATION, &[(0.0, [0.0, 0.6, 0.0, 0.8])]),
                ChannelSpec::vector(SCALE, &[(0.0, [2.0, 3.0, 4.0])]),
                ChannelSpec::float(VISIBILITY, &[(0.0, 0.25)]),
            ],
        })
        .collect();
    let animation_package = build_animation(&tracks)?;
    let animation = fas::parse(&animation_package, 64, fas::Limits::default())?
        .ok_or_else(|| other("missing fixture animation"))?;
    let ordinary = ScenePose::sample(&tree, segment.offset, &animation, 0.0, false)?;
    let actor = ScenePose::sample_actor(&tree, segment.offset, &animation, 0.0, false)?;
    assert_eq!(ordinary.node(0).position, Some([10.0, 20.0, 30.0]));
    assert_eq!(ordinary.node(0).rotation, Some([0.0, 0.6, 0.0, 0.8]));
    assert_eq!(ordinary.node(0).scale, Some([2.0, 3.0, 4.0]));
    assert_eq!(ordinary.node(0).visibility, Some(0.25));
    assert_eq!(actor.node(0), pose::NodePose::default());
    for index in 1..names.len() {
        assert_eq!(actor.node(index), ordinary.node(index));
    }
    assert_eq!(actor.bindings(), ordinary.bindings());
    assert_eq!(actor.cursor(), ordinary.cursor());
    assert_eq!(actor.refusals(), ordinary.refusals());

    let mut sampled = lycoris_assets::animation::Pose::prepare(&animation)?;
    let mut scratch = lycoris_assets::animation::Scratch::new();
    scratch.prepare(&animation)?;
    lycoris_assets::animation::sample_into(&animation, 0.0, false, &mut sampled, &mut scratch)?;
    let applied = ScenePose::apply_actor(&tree, segment.offset, &animation, 0.0, &sampled, false)?;
    let raw_applied = ScenePose::apply(&tree, segment.offset, &animation, 0.0, &sampled, false)?;
    assert_eq!(applied.node(0), actor.node(0));
    assert_eq!(
        raw_applied.node(0),
        ordinary.node(0),
        "actor application must not mutate sampled root motion"
    );
    assert_eq!(applied.node(1), actor.node(1));
    Ok(())
}

#[test]
fn a_visibility_channel_raises_a_node_the_file_hides_and_lowers_one_it_shows() -> io::Result<()> {
    let nodes = [NodeSpec::new("hidden", 0.0), NodeSpec::new("shown", 1.0)];
    let options = BuildOptions::default();

    let stored = {
        let package = build_package(&nodes)?;
        let segments = chain::segments(&package, 64)?;
        scene::build_package(&package, &segments, &options)?
    };
    assert_eq!(stored.list.items.len(), 1);
    assert_eq!(stored.list.items[0].name.as_deref(), Some("shown#0"));
    assert_eq!(stored.hidden_at_spawn.len(), 1);
    assert!(stored.raised_by_pose.is_empty());

    let tracks = [
        TrackSpec {
            name: "hidden",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 0.0), (50.0, 1.0)])],
        },
        TrackSpec {
            name: "shown",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0), (50.0, 0.0)])],
        },
    ];
    let (pose, prepared) = posed(&nodes, &tracks, 45.0, &options)?;
    assert_eq!(pose.refusals(), 0);
    assert_eq!(pose.node(0).visibility, Some(0.9));
    assert_eq!(pose.node(1).visibility, Some(0.100000024));
    assert_eq!(prepared.list.items.len(), 1);
    assert_eq!(
        prepared.list.items[0].name.as_deref(),
        Some("hidden#0"),
        "the raised node is the one that draws"
    );
    assert_eq!(prepared.hidden_at_spawn.len(), 1);
    assert_eq!(prepared.raised_by_pose.len(), 1);
    assert_eq!(prepared.raised_by_pose[0].0, 0);
    Ok(())
}

#[test]
fn a_posed_visibility_is_ignored_without_the_render_gate() -> io::Result<()> {
    let nodes = [NodeSpec {
        render_flags: 0,
        ..NodeSpec::new("plane", 0.0)
    }];
    let tracks = [TrackSpec {
        name: "plane",
        channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 0.0), (50.0, 0.0)])],
    }];
    let (pose, prepared) = posed(&nodes, &tracks, 45.0, &BuildOptions::default())?;
    assert_eq!(pose.node(0).visibility, Some(0.0));
    assert_eq!(prepared.list.items.len(), 1);
    assert!(prepared.hidden_at_spawn.is_empty());
    Ok(())
}

fn named_request(
    name: &str,
    value: f32,
    with_children: bool,
) -> lycoris_engine::background::VisibilityRequest {
    let mut bytes = [0u8; lycoris_engine::background::VISIBILITY_NAME_BYTES];
    bytes[..name.len()].copy_from_slice(name.as_bytes());
    lycoris_engine::background::VisibilityRequest {
        slot: 0,
        target: lycoris_engine::background::VisibilityTarget::Named,
        value,
        with_children,
        light_shadow_mode: None,
        name: bytes,
        name_len: name.len(),
    }
}

#[test]
fn a_named_visibility_request_shows_a_node_the_file_hides() -> io::Result<()> {
    let nodes = [
        NodeSpec::new("treasure02x", 0.0),
        NodeSpec::new("treasure01", 1.0),
    ];
    let options = BuildOptions::default();
    let package = build_package(&nodes)?;
    let segments = chain::segments(&package, 64)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("fixture has no tree"))?;
    let tree = ssf::parse(tree_segment, 64, 64)?;

    let stored = scene::build_package(&package, &segments, &options)?;
    assert_eq!(stored.hidden_at_spawn.len(), 1);

    let mut pose = ScenePose::stored();
    let absent = named_request("absent", 1.0, true);
    assert!(!pose.apply_named_visibility(&tree, tree_segment.offset, [&absent])?);
    assert!(pose.is_stored());

    let show = named_request("treasure02", 1.0, true);
    assert!(pose.apply_named_visibility(&tree, tree_segment.offset, [&show])?);
    assert_eq!(pose.node(0).visibility, Some(1.0));
    assert!(!pose.node(0).hidden_6c_40);
    assert_eq!(pose.node(1).visibility, None, "a prefix that differs");

    let prepared = scene::build_package_posed(&package, &segments, &options, &pose)?;
    assert!(prepared.hidden_at_spawn.is_empty());
    assert_eq!(prepared.list.items.len(), 2);
    assert!(
        prepared
            .list
            .items
            .iter()
            .any(|item| item.name.as_deref() == Some("treasure02x#0"))
    );
    assert_eq!(prepared.raised_by_pose.len(), 1);
    assert_eq!(prepared.raised_by_pose[0].0, 0);
    Ok(())
}

#[test]
fn a_named_hide_sticks_on_an_ungated_node_until_a_later_request_shows_it() -> io::Result<()> {
    let nodes = [NodeSpec {
        render_flags: 0,
        ..NodeSpec::new("lid", 1.0)
    }];
    let options = BuildOptions::default();
    let package = build_package(&nodes)?;
    let segments = chain::segments(&package, 64)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("fixture has no tree"))?;
    let tree = ssf::parse(tree_segment, 64, 64)?;
    let hide = named_request("lid", 0.0, false);
    let show = named_request("lid", 1.0, false);

    let mut hidden = ScenePose::stored();
    assert!(hidden.apply_named_visibility(&tree, tree_segment.offset, [&hide])?);
    assert!(hidden.node(0).hidden_6c_40);
    let prepared = scene::build_package_posed(&package, &segments, &options, &hidden)?;
    assert!(prepared.list.items.is_empty());
    assert_eq!(prepared.hidden_at_spawn.len(), 1);

    let mut shown = ScenePose::stored();
    assert!(shown.apply_named_visibility(&tree, tree_segment.offset, [&hide, &show])?);
    assert!(!shown.node(0).hidden_6c_40);
    assert_eq!(shown.node(0).visibility, Some(1.0));
    let prepared = scene::build_package_posed(&package, &segments, &options, &shown)?;
    assert_eq!(prepared.list.items.len(), 1);
    assert!(prepared.hidden_at_spawn.is_empty());
    Ok(())
}

#[test]
fn a_named_request_leaves_a_sampled_visibility_lane_to_the_animation() -> io::Result<()> {
    let nodes = [NodeSpec::new("door", 1.0)];
    let package = build_package(&nodes)?;
    let segments = chain::segments(&package, 64)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("fixture has no tree"))?;
    let tree = ssf::parse(tree_segment, 64, 64)?;
    let tracks = [TrackSpec {
        name: "door",
        channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 0.0), (50.0, 0.0)])],
    }];
    let animation_package = build_animation(&tracks)?;
    let animation = fas::parse(&animation_package, 64, fas::Limits::default())?
        .ok_or_else(|| other("fixture animation has no HFAS"))?;
    let mut pose = ScenePose::sample(&tree, tree_segment.offset, &animation, 10.0, false)?;
    assert_eq!(pose.node(0).visibility, Some(0.0));

    let show = named_request("door", 1.0, false);
    assert!(pose.apply_named_visibility(&tree, tree_segment.offset, [&show])?);
    assert_eq!(pose.node(0).visibility, Some(0.0), "animation owns it");
    assert!(!pose.node(0).hidden_6c_40, "the call-time value shows it");
    let options = BuildOptions::default();
    let prepared = scene::build_package_posed(&package, &segments, &options, &pose)?;
    assert!(prepared.list.items.is_empty());
    assert_eq!(prepared.hidden_at_spawn.len(), 1);
    Ok(())
}

#[test]
fn a_colour_and_alpha_rate_scale_the_colour_sum_and_move_the_bucket() -> io::Result<()> {
    let nodes = [NodeSpec::new("plane", 1.0)];
    let options = BuildOptions::default();
    let neutral = {
        let package = build_package(&nodes)?;
        let segments = chain::segments(&package, 64)?;
        scene::build_package(&package, &segments, &options)?
    };
    // Three vertices, four columns, every byte 128 = 1.0 on the GS scale.
    assert_eq!(neutral.list.items[0].colour_sum, 12.0);
    assert_eq!(neutral.list.items[0].bucket, bucket::UNSORTED_DEFAULT);

    let tracks = [TrackSpec {
        name: "plane",
        channels: vec![
            ChannelSpec::vector(COLOUR_RATE, &[(0.0, [2.0, 1.0, 0.5])]),
            ChannelSpec::float(ALPHA_RATE, &[(0.0, 0.25)]),
        ],
    }];
    let (pose, prepared) = posed(&nodes, &tracks, 0.0, &options)?;
    assert_eq!(pose.node(0).effective_colour_rate(), [2.0, 1.0, 0.5, 0.25]);
    assert!(pose.node(0).extends_transparent());
    let item = &prepared.list.items[0];
    // Per vertex: 128*2 clamps to 255 (the GS byte saturates), 128*1 = 128,
    // 128*0.5 = 64, 128*0.25 = 32. Three vertices, over the 128 scale.
    assert_eq!(item.colour_sum, 3.0 * (255.0 + 128.0 + 64.0 + 32.0) / 128.0);

    assert_eq!(item.bucket, bucket::OPAQUE_DEFAULT);
    Ok(())
}

/// Position, rotation and scale channels replace the node's authored local
/// channels and leave the rest of the transform alone.
#[test]
fn transform_channels_replace_the_authored_local_channels() -> io::Result<()> {
    let nodes = [NodeSpec::new("plane", 1.0)];
    let tracks = [TrackSpec {
        name: "plane",
        channels: vec![
            ChannelSpec::vector(POSITION, &[(0.0, [1.0, 2.0, 3.0]), (10.0, [3.0, 4.0, 5.0])]),
            ChannelSpec::quaternion(ROTATION, &[(0.0, [0.0, 0.0, 0.0, 1.0])]),
            ChannelSpec::vector(SCALE, &[(0.0, [2.0, 2.0, 2.0])]),
        ],
    }];
    let (pose, _) = posed(&nodes, &tracks, 5.0, &BuildOptions::default())?;
    let node = pose.node(0);

    assert_eq!(node.position, Some([2.0, 3.0, 4.0]));
    assert_eq!(node.rotation, Some([0.0, 0.0, 0.0, 1.0]));
    assert_eq!(node.scale, Some([2.0, 2.0, 2.0]));

    let authored = ssf::TransformChannels {
        rotation: [0.5, 0.5, 0.5, 0.5],
        position: [5.0, 0.0, 0.0],
        scale: [1.0, 1.0, 1.0],
    };
    let composed = node.local_transform(authored);
    assert_eq!(composed.position, [2.0, 3.0, 4.0]);
    assert_eq!(composed.scale, [2.0, 2.0, 2.0]);
    // The pivot channels are untouched; only the local ones are overridden.
    assert_eq!(
        node.local_transform(authored).rotation,
        [0.0, 0.0, 0.0, 1.0]
    );
    Ok(())
}

#[test]
fn the_cursor_binding_can_reach_a_later_node_of_a_repeated_name() -> io::Result<()> {
    let nodes = [
        NodeSpec::new("Box25", 0.0),
        NodeSpec::new("other", 0.0),
        NodeSpec::new("Box25", 0.0),
    ];
    let tracks = [
        TrackSpec {
            name: "other",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
        },
        TrackSpec {
            name: "Box25",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
        },
    ];
    let (pose, prepared) = posed(&nodes, &tracks, 0.0, &BuildOptions::default())?;
    assert_eq!(
        pose.bindings()
            .iter()
            .map(|binding| binding.node)
            .collect::<Vec<_>>(),
        vec![Some(1), Some(2)]
    );
    assert_eq!(pose.node(0).visibility, None, "node 0 is never reached");
    assert_eq!(pose.node(2).visibility, Some(1.0));
    let names: Vec<Option<&str>> = prepared
        .list
        .items
        .iter()
        .map(|item| item.name.as_deref())
        .collect();
    assert_eq!(names, vec![Some("other#0"), Some("Box25#0")]);
    assert_eq!(prepared.raised_by_pose.len(), 2);
    Ok(())
}

#[test]
fn two_tracks_of_one_name_bind_the_same_node_and_the_later_one_wins() -> io::Result<()> {
    let nodes = [NodeSpec::new("Box25", 0.0), NodeSpec::new("Box25", 0.0)];
    let tracks = [
        TrackSpec {
            name: "Box25",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
        },
        TrackSpec {
            name: "Box25",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 0.0)])],
        },
    ];
    let (pose, prepared) = posed(&nodes, &tracks, 0.0, &BuildOptions::default())?;
    assert_eq!(
        pose.bindings()
            .iter()
            .map(|binding| binding.node)
            .collect::<Vec<_>>(),
        vec![Some(0), Some(0)]
    );
    assert_eq!(pose.node(0).visibility, Some(0.0));
    assert_eq!(pose.node(1).visibility, None);
    assert!(prepared.list.items.is_empty());
    Ok(())
}

#[test]
fn the_cursor_wraps_to_reach_a_node_behind_it() -> io::Result<()> {
    let nodes = [NodeSpec::new("first", 0.0), NodeSpec::new("second", 0.0)];
    let tracks = [
        TrackSpec {
            name: "second",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
        },
        TrackSpec {
            name: "first",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
        },
    ];
    let (pose, prepared) = posed(&nodes, &tracks, 0.0, &BuildOptions::default())?;
    assert_eq!(
        pose.bindings()
            .iter()
            .map(|binding| binding.node)
            .collect::<Vec<_>>(),
        vec![Some(1), Some(0)]
    );
    assert_eq!(prepared.list.items.len(), 2);
    Ok(())
}

#[test]
fn the_name_hash_sums_signed_bytes_to_the_terminator() {
    assert_eq!(pose::name_hash(b"AB"), 0x41 + 0x42);
    assert_eq!(pose::name_hash(b"AB\0ZZ"), 0x41 + 0x42);
    assert_eq!(pose::name_hash(b""), 0);
    // A half-width katakana lead byte is negative under `lb`.
    assert_eq!(pose::name_hash(&[0xb5, 0x41]), (-0x4bi32 + 0x41) as u32);
    // Seventeen bytes: the seventeenth is never read.
    assert_eq!(pose::name_hash(&[1u8; 17]), 16);
}

// ---------------------------------------------------------------------------
// The node set: one tree per handler
// ---------------------------------------------------------------------------

/// The pose is refused for the other tree of the same package, so a two-tree
/// package composes the untargeted tree from its authored channels.
#[test]
fn a_multi_tree_package_poses_only_the_tree_the_pose_was_sampled_against() -> io::Result<()> {
    let first = [NodeSpec::new("BoxA", 1.0)];
    let second = [NodeSpec::new("BoxB", 1.0)];
    let tracks = [
        TrackSpec {
            name: "BoxA",
            channels: vec![ChannelSpec::vector(POSITION, &[(0.0, [11.0, 0.0, 0.0])])],
        },
        TrackSpec {
            name: "BoxB",
            channels: vec![ChannelSpec::vector(POSITION, &[(0.0, [22.0, 0.0, 0.0])])],
        },
    ];
    let (package, pose) = posed_tree(&[&first, &second], 0, &tracks, 0.0)?;
    let segments = chain::segments(&package, 64)?;
    let trees: Vec<_> = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .collect();
    assert_eq!(trees.len(), 2);
    assert!(pose.applies_to(trees[0].offset));
    assert!(!pose.applies_to(trees[1].offset));

    let instances = pose::prepare_posed(
        &segments,
        lycoris_assets::transform::translated_root([0.0, 0.0, 0.0])?,
        lycoris_assets::transform::ScaleFlagMode::Authored,
        lycoris_formats::model::Limits {
            records: 64,
            vertices: 1024,
            triangles: 1024,
        },
        &pose,
    )?;
    assert_eq!(instances.len(), 2);
    // The posed tree's vertex moved to the sampled x; the other kept the
    // fixture's authored 5.0.
    let posed_x = instances[0].prepared.meshes[0].geometry.positions[0][0];
    let stored_x = instances[1].prepared.meshes[0].geometry.positions[0][0];
    assert!((posed_x - 11.0).abs() < 1e-3, "posed tree x was {posed_x}");
    assert!(
        (stored_x - 5.0).abs() < 1e-3,
        "stored tree x was {stored_x}"
    );
    Ok(())
}

#[test]
fn a_morph_channel_addresses_its_target_by_the_parameter_word() -> io::Result<()> {
    let nodes = [NodeSpec::new("MorphObject", 1.0)];
    let tracks = [TrackSpec {
        name: "MorphObject",
        channels: vec![
            ChannelSpec::float(MORPH, &[(0.0, 0.0), (10.0, 100.0)]).with_morph_target(4),
            ChannelSpec::float(MORPH, &[(0.0, 60.0), (10.0, 60.0)]).with_morph_target(9),
        ],
    }];
    let (pose, _) = posed(&nodes, &tracks, 5.0, &BuildOptions::default())?;
    assert_eq!(pose.morph_writes().len(), 2);
    assert_eq!(pose.morph_writes()[0].target_id, 4);
    assert_eq!(pose.morph_writes()[0].node, 0);
    assert_eq!(pose.morph_writes()[0].channel, 0);
    assert_eq!(pose.morph_weight(0, 4), Some(50.0));
    assert_eq!(pose.morph_weight(0, 9), Some(60.0));

    assert_eq!(pose.morph_weight(0, 3), None);
    // Nothing about the node's own transform or colour moved.
    assert_eq!(pose.node(0).visibility, None);
    assert!(!pose.node(0).colour_rate_written);
    // A morph write is a destination, not an unmapped handler.
    assert!(
        pose.diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.type_id != Some(MORPH))
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The live handler table
// ---------------------------------------------------------------------------

/// `ScenePose::paint_identity` is the identity a **paint list** depends on, and
/// nothing else. A tick that only moved an actor — a position, rotation or
/// scale lane — keeps it, which is what lets a consumer hold one prepared paint
/// list and one prepared submission plan across that tick; a visibility or
/// colour-rate lane that moved changes it, because `build_tree_posed` reads
/// exactly those two and nothing more.
#[test]
fn the_paint_identity_covers_visibility_and_the_colour_rate_and_not_the_transform() -> io::Result<()>
{
    let nodes = [NodeSpec::new("root", 1.0)];
    let options = BuildOptions::default();
    let sample = |channel: ChannelSpec| -> io::Result<ScenePose> {
        let tracks = [TrackSpec {
            name: "root",
            channels: vec![channel],
        }];
        Ok(posed(&nodes, &tracks, 0.0, &options)?.0)
    };

    let still = sample(ChannelSpec::vector(POSITION, &[(0.0, [0.0, 0.0, 0.0])]))?;
    let moved = sample(ChannelSpec::vector(POSITION, &[(0.0, [7.0, -3.0, 1.5])]))?;
    assert_eq!(
        still.node(0).position,
        Some([0.0, 0.0, 0.0]),
        "the fixture really did move the node"
    );
    assert_eq!(moved.node(0).position, Some([7.0, -3.0, 1.5]));
    assert_eq!(
        still.paint_identity(),
        moved.paint_identity(),
        "a placement that only moved keeps its paint identity"
    );

    let turned = sample(ChannelSpec::quaternion(
        ROTATION,
        &[(0.0, [0.0, 0.5, 0.0, 0.866])],
    ))?;
    assert_eq!(
        still.paint_identity(),
        turned.paint_identity(),
        "so does one that only turned"
    );

    let lowered = sample(ChannelSpec::float(VISIBILITY, &[(0.0, 0.0)]))?;
    assert_ne!(
        still.paint_identity(),
        lowered.paint_identity(),
        "a visibility lane decides what is submitted at all"
    );

    let tinted = sample(ChannelSpec::float(ALPHA_RATE, &[(0.0, 0.5)]))?;
    assert_ne!(
        still.paint_identity(),
        tinted.paint_identity(),
        "a colour rate scales the vertex colours and can move the bucket"
    );

    // The stored pose is the engine's own state when no controller list exists,
    // and it must be one stable identity rather than an accident of whichever
    // reusable buffer a picture happened to be handed.
    assert_eq!(
        ScenePose::stored().paint_identity(),
        ScenePose::stored().paint_identity()
    );
    assert_ne!(ScenePose::stored().paint_identity(), still.paint_identity());
    Ok(())
}

// ---------------------------------------------------------------------------
// The two-stage split: a retained pose-independent unpack
// ---------------------------------------------------------------------------

/// One draw header, as the comparison reads it.
type MaterialBits<'a> = (usize, &'a [u8], [u32; 2], Option<[u32; 2]>);

/// Everything one prepared instance holds, as bit patterns, so "identical"
/// means identical and not "close".
fn instance_bits(instances: &[lycoris_assets::assembly::Instance<'_>]) -> Vec<String> {
    instances
        .iter()
        .map(|instance| {
            let meshes: Vec<String> = instance
                .prepared
                .meshes
                .iter()
                .map(|mesh| {
                    let geometry = &mesh.geometry;
                    let bits = |values: &[[f32; 3]]| {
                        values
                            .iter()
                            .map(|value| value.map(f32::to_bits))
                            .collect::<Vec<_>>()
                    };
                    format!(
                        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
                        geometry.record_offset,
                        bits(&geometry.positions),
                        geometry.triangles,
                        geometry.colours,
                        geometry.normals.as_deref().map(bits),
                        geometry.uvs.as_ref().map(|uvs| uvs
                            .iter()
                            .map(|uv| uv.map(f32::to_bits))
                            .collect::<Vec<_>>()),
                        mesh.material,
                    )
                })
                .collect();
            let materials: Vec<MaterialBits<'_>> = instance
                .prepared
                .materials
                .iter()
                .map(|record| {
                    (
                        record.offset,
                        record.raw,
                        record.texture,
                        record.second_texture,
                    )
                })
                .collect();
            format!(
                "{:?}|{}|{}|{:?}|{:?}|{:?}|{:?}",
                instance.attachment,
                instance.segment_index,
                instance.shadow_flags,
                instance.shadow_parameters,
                meshes,
                materials,
                instance.prepared.outgoing,
            )
        })
        .collect()
}

fn fixture_limits() -> lycoris_formats::model::Limits {
    lycoris_formats::model::Limits {
        records: 64,
        vertices: 1024,
        triangles: 1024,
    }
}

/// The pose-independent stage is retained and the pose-dependent stage runs
/// over it, and the result is what the single-stage path produces — over
/// several frames, with the cache warm, and after the buffers a previous frame
/// was handed out in have come back through `recycle`.
#[test]
fn the_retained_unpack_reproduces_the_single_stage_geometry() -> io::Result<()> {
    let nodes = [NodeSpec::new("Box01", 1.0), NodeSpec::new("Box02", 1.0)];
    let tracks = [
        TrackSpec {
            name: "Box01",
            channels: vec![ChannelSpec::vector(
                POSITION,
                &[(0.0, [0.0, 0.0, 0.0]), (10.0, [7.5, -3.25, 1.0])],
            )],
        },
        TrackSpec {
            name: "Box02",
            channels: vec![ChannelSpec::vector(
                POSITION,
                &[(0.0, [1.0, 2.0, 3.0]), (10.0, [-4.0, 0.5, 6.0])],
            )],
        },
    ];
    let root = lycoris_assets::transform::translated_root([2.0, -1.0, 0.5])?;
    let mode = lycoris_assets::transform::ScaleFlagMode::Authored;
    let mut cache = pose::PackageUnpack::default();
    assert!(cache.is_empty());
    for frame in [0.0f32, 2.5, 5.0, 7.5, 10.0] {
        let (package, posed) = posed_tree(&[&nodes], 0, &tracks, frame)?;
        let segments = chain::segments(&package, 64)?;
        let single = pose::prepare_posed(&segments, root, mode, fixture_limits(), &posed)?;
        let staged = pose::prepare_posed_retained(
            &segments,
            root,
            mode,
            fixture_limits(),
            &posed,
            &mut cache,
        )?;
        assert_eq!(
            instance_bits(&staged),
            instance_bits(&single),
            "frame {frame}: the two-stage path is the single-stage path, bit for bit"
        );
        // Hand the buffers back, which is what a per-tick caller does and what
        // makes the next frame reuse them instead of allocating.
        cache.recycle(staged);
    }
    // Each frame above built and dropped its own package, so the counters there
    // depend on whether the allocator handed the next one the same address.
    // What is checked next is the warm case, on a cache of its own and one
    // package held for the whole of it.
    let (package, posed) = posed_tree(&[&nodes], 0, &tracks, 4.0)?;
    let segments = chain::segments(&package, 64)?;
    let mut warm = pose::PackageUnpack::default();
    let first =
        pose::prepare_posed_retained(&segments, root, mode, fixture_limits(), &posed, &mut warm)?;
    let expected = instance_bits(&first);
    warm.recycle(first);
    assert_eq!(warm.misses(), 2, "two attachments, both unpacked");
    assert_eq!(warm.hits(), 0, "nothing was retained for them yet");
    assert_eq!(warm.len(), 2);
    assert!(warm.retained_bytes() > 0);
    for _ in 0..3 {
        let again = pose::prepare_posed_retained(
            &segments,
            root,
            mode,
            fixture_limits(),
            &posed,
            &mut warm,
        )?;
        assert_eq!(
            instance_bits(&again),
            expected,
            "a hit is the same geometry"
        );
        warm.recycle(again);
    }
    assert_eq!(warm.hits(), 6, "three calls, two attachments each");
    assert_eq!(warm.misses(), 2, "and nothing unpacked again");
    // A shared copy serves the same decoded records to another content, with
    // its own empty pool: the same geometry and no unpack.
    let mut copy = warm.share()?;
    assert_eq!(copy.len(), warm.len());
    assert_eq!(copy.retained_bytes(), warm.retained_bytes());
    let shared =
        pose::prepare_posed_retained(&segments, root, mode, fixture_limits(), &posed, &mut copy)?;
    assert_eq!(
        instance_bits(&shared),
        expected,
        "a shared copy is the same geometry"
    );
    assert_eq!(
        copy.misses(),
        2,
        "the shared records were not unpacked again"
    );
    assert_eq!(
        copy.hits(),
        8,
        "both attachments served from the shared records"
    );
    Ok(())
}

/// The retained unpack is scoped to one package, one scale-flag mode and one
/// set of limits, and it is emptied when any of them moves — and by its own
/// byte budget, which it reports rather than exceeding.
#[test]
fn the_retained_unpack_is_keyed_and_evicted() -> io::Result<()> {
    let nodes = [NodeSpec::new("Box01", 1.0)];
    let other_nodes = [NodeSpec::new("Box01", 1.0), NodeSpec::new("Box02", 1.0)];
    let tracks = [TrackSpec {
        name: "Box01",
        channels: vec![ChannelSpec::vector(POSITION, &[(0.0, [1.0, 0.0, 0.0])])],
    }];
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let authored = lycoris_assets::transform::ScaleFlagMode::Authored;
    let inherit = lycoris_assets::transform::ScaleFlagMode::ForceInherit;

    let (package, posed) = posed_tree(&[&nodes], 0, &tracks, 0.0)?;
    let segments = chain::segments(&package, 64)?;
    let (second, second_posed) = posed_tree(&[&other_nodes], 0, &tracks, 0.0)?;
    let second_segments = chain::segments(&second, 64)?;

    let mut cache = pose::PackageUnpack::default();
    let warm = |cache: &mut pose::PackageUnpack, mode, limits| -> io::Result<()> {
        let instances = pose::prepare_posed_retained(&segments, root, mode, limits, &posed, cache)?;
        cache.recycle(instances);
        Ok(())
    };
    warm(&mut cache, authored, fixture_limits())?;
    assert_eq!((cache.hits(), cache.misses()), (0, 1));
    warm(&mut cache, authored, fixture_limits())?;
    assert_eq!(
        (cache.hits(), cache.misses()),
        (1, 1),
        "the same scope hits"
    );

    // A different scale-flag mode is a different scope, so the cache empties.
    warm(&mut cache, inherit, fixture_limits())?;
    assert_eq!((cache.hits(), cache.misses()), (1, 2));
    assert_eq!(cache.evictions(), 1);

    // So is a different limit set.
    let tighter = lycoris_formats::model::Limits {
        records: 32,
        ..fixture_limits()
    };
    warm(&mut cache, inherit, tighter)?;
    assert_eq!((cache.hits(), cache.misses()), (1, 3));
    assert_eq!(cache.evictions(), 2);

    // And so is a different package: the entries of the one before it are gone,
    // never served for the new one's records.
    let moved = pose::prepare_posed_retained(
        &second_segments,
        root,
        inherit,
        tighter,
        &second_posed,
        &mut cache,
    )?;
    assert_eq!(instance_bits(&moved).len(), 2);
    assert_eq!(
        (cache.hits(), cache.misses()),
        (1, 5),
        "both attachments of the new package were unpacked, neither served"
    );
    assert_eq!(cache.evictions(), 3);
    cache.recycle(moved);

    // The byte budget is a ceiling, not a suggestion: a cache that cannot hold
    // one attachment retains nothing and still prepares it correctly.
    let mut tiny = pose::PackageUnpack::new(1);
    let reference = pose::prepare_posed_retained(
        &segments,
        root,
        authored,
        fixture_limits(),
        &posed,
        &mut tiny,
    )?;
    let single = pose::prepare_posed(&segments, root, authored, fixture_limits(), &posed)?;
    assert_eq!(instance_bits(&reference), instance_bits(&single));
    assert_eq!(tiny.retained_bytes(), 0);
    assert!(tiny.is_empty(), "nothing was retained over the budget");
    assert_eq!(tiny.hits(), 0);
    // `clear` releases the entries and is what retiring a package's content
    // does; the counters survive it, because they count the run and not what
    // the cache is holding now.
    assert!(cache.retained_bytes() > 0);
    cache.clear();
    assert_eq!(cache.retained_bytes(), 0);
    assert!(cache.is_empty());
    assert_eq!(cache.hits(), 1);
    Ok(())
}

/// Two live skinned placements, including 416/25's dominant Ethereal Queen,
/// posed by their own clips and prepared both ways over moving frames with the
/// cache warm and its buffers recycled. This is the case the synthetic fixture
/// cannot reach — a physique modifier, a bone palette and per-vertex skinning
/// — and it is where a retained unpack would show stale slots, weights or a
/// stale palette.
///
/// Skips with a printed reason when `LYCORIS_GAME_PATH` is unset or the source
/// is absent; game bytes are never copied into the repository.
#[test]
fn a_real_placement_prepares_identically_from_a_retained_unpack() -> io::Result<()> {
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
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let limits = lycoris_formats::model::Limits {
        records: 65536,
        vertices: 4 * 1024 * 1024,
        triangles: 4 * 1024 * 1024,
    };
    let mode = lycoris_assets::transform::ScaleFlagMode::ForceInherit;
    for (model, clip, frame_step, invalidation_frame) in [
        ("1207#0.1/1~0", "1207#1.1/2", 1.5, 17.25),
        ("1447#0.1/1~0", "1447#1.1/2", 5.0, 42.5),
    ] {
        let package = vfs.read(&model.parse()?)?;
        let animation_package = vfs.read(&clip.parse()?)?;
        let segments = chain::segments(&package, 4096)?;
        let tree_segment = segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .ok_or_else(|| io::Error::other(format!("{model} carries no FSS tree")))?;
        let tree = ssf::parse(tree_segment, 65536, 65536)?;
        let animation = fas::parse(&animation_package, 4096, fas::Limits::default())?
            .ok_or_else(|| io::Error::other(format!("{clip} carries no HFAS")))?;
        let mut cache = pose::PackageUnpack::default();
        let mut skinned = false;
        let mut previous = None;
        let mut moved = false;
        // Keep placement fixed here: a changed result must come from the clip
        // and its rebuilt palette, rather than being explained by root travel.
        let root = lycoris_assets::transform::translated_root([1.25, 1.5, -0.75])?;
        for step in 0..24u32 {
            let frame = f32::from(u16::try_from(step).map_err(io::Error::other)?) * frame_step;
            let posed = ScenePose::sample(&tree, tree_segment.offset, &animation, frame, false)?;
            let single = pose::prepare_posed(&segments, root, mode, limits, &posed)?;
            let staged =
                pose::prepare_posed_retained(&segments, root, mode, limits, &posed, &mut cache)?;
            let expected = instance_bits(&single);
            let actual = instance_bits(&staged);
            assert_eq!(
                actual, expected,
                "{model} frame {frame}: retained and fresh geometry differ"
            );
            moved |= previous.as_ref().is_some_and(|last| last != &expected);
            previous = Some(expected);
            skinned |= single.iter().any(|instance| {
                instance.prepared.meshes.iter().any(|mesh| {
                    mesh.geometry.normals.is_some() && !mesh.geometry.positions.is_empty()
                })
            });
            cache.recycle(staged);
        }
        assert_eq!(
            cache.evictions(),
            0,
            "{model}: one package, mode and limit set must not evict"
        );
        assert!(skinned, "{model}: the deformation path was exercised");
        assert!(
            moved,
            "{model}: moving clip frames must change the fixed-root geometry"
        );
        assert!(cache.hits() > 0 && cache.retained_bytes() > 0);
        assert!(
            cache.record_skin_decodes() > 0,
            "{model}: the cold pass decoded immutable record streams"
        );
        assert!(
            cache.record_skin_hits() > 0,
            "{model}: warm passes reused streams while rebuilding palettes"
        );

        // The existing PackageUnpack scope is also the skin-decode scope.
        // Moving the mode invalidates both together, after which the new cold
        // result remains bit-identical to the uncached path.
        let decodes = cache.record_skin_decodes();
        let authored = lycoris_assets::transform::ScaleFlagMode::Authored;
        let posed = ScenePose::sample(
            &tree,
            tree_segment.offset,
            &animation,
            invalidation_frame,
            false,
        )?;
        let moved_root = lycoris_assets::transform::translated_root([3.0, -2.0, 0.25])?;
        let fresh = pose::prepare_posed(&segments, moved_root, authored, limits, &posed)?;
        let invalidated = pose::prepare_posed_retained(
            &segments, moved_root, authored, limits, &posed, &mut cache,
        )?;
        assert_eq!(
            instance_bits(&invalidated),
            instance_bits(&fresh),
            "{model}: invalidated cache differs from fresh preparation"
        );
        assert!(
            cache.record_skin_decodes() > decodes,
            "{model}: a scope change must decode instead of serving old streams"
        );
    }
    Ok(())
}

#[test]
fn polygon_child_inherits_particle_parent_stored_and_animated_matrix() -> io::Result<()> {
    use lycoris_assets::transform::{self, ScaleFlagMode};
    let mut parent = NodeSpec::new("particle", 1.0);
    parent.position = [10.0, 20.0, 30.0];
    let mut child = NodeSpec::new("polygon", 1.0);
    child.position = [1.0, 2.0, 3.0];
    let mut package = build_package(&[parent, child])?;
    package[32 + 0x0f] = 10;
    put_u32(&mut package, 32 + NODE_SIZE + 4, 0)?;
    let segments = chain::segments(&package, 64)?;
    let segment = &segments[0];
    let tree = ssf::parse(segment, 64, 64)?;
    let root = transform::translated_root([0.0; 3])?;
    let stored = transform::evaluate_tree(&tree, root, ScaleFlagMode::ForceInherit, 64)?;
    let world = stored[1]
        .ok_or_else(|| other("missing child matrix"))?
        .world;
    assert_eq!([world[0][3], world[1][3], world[2][3]], [11.0, 22.0, 33.0]);
    let animation_bytes = build_animation(&[TrackSpec {
        name: "particle",
        channels: vec![ChannelSpec::vector(POSITION, &[(0.0, [40.0, 50.0, 60.0])])],
    }])?;
    let animation = fas::parse(&animation_bytes, 64, fas::Limits::default())?
        .ok_or_else(|| other("missing animation"))?;
    let pose = ScenePose::sample(&tree, segment.offset, &animation, 0.0, false)?;
    let animated = pose::evaluate_tree_posed(
        &tree,
        segment.offset,
        root,
        ScaleFlagMode::ForceInherit,
        64,
        &pose,
    )?;
    let world = animated[1]
        .ok_or_else(|| other("missing animated child matrix"))?
        .world;
    assert_eq!([world[0][3], world[1][3], world[2][3]], [41.0, 52.0, 63.0]);
    Ok(())
}

#[test]
fn command32_scale_changes_evaluated_render_matrix() -> io::Result<()> {
    let mut package = build_package(&[NodeSpec::new("scaled_mesh", 1.0)])?;
    // This fixture's general-purpose nodes leave pivot lanes zero. Give this
    // node the identity pivot so its ordinary local scale reaches world.
    let node_at = 16 + 12 + 4;
    put_u32(&mut package, node_at + 0x54 + 12, 1.0f32.to_bits())?;
    for axis in 0..3 {
        put_u32(&mut package, node_at + 0x74 + axis * 4, 1.0f32.to_bits())?;
    }
    let segments = chain::segments(&package, 64)?;
    let tree = ssf::parse(&segments[0], 64, 64)?;
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let mode = lycoris_assets::transform::ScaleFlagMode::Authored;
    let stored = pose::evaluate_tree_posed(
        &tree,
        segments[0].offset,
        root,
        mode,
        64,
        &ScenePose::stored(),
    )?;
    let mut scaled_pose = ScenePose::stored();
    scaled_pose.set_node_scales(segments[0].offset, 1, [(0, [2.0; 3])])?;
    let scaled =
        pose::evaluate_tree_posed(&tree, segments[0].offset, root, mode, 64, &scaled_pose)?;
    let before = stored[0]
        .as_ref()
        .ok_or_else(|| other("stored matrix absent"))?
        .world;
    let after = scaled[0]
        .as_ref()
        .ok_or_else(|| other("scaled matrix absent"))?
        .world;
    println!("stored matrix {before:?}; scaled matrix {after:?}");
    assert_ne!(before[0][0], 0.0, "fixture has a nonzero basis");
    assert_ne!(
        before, after,
        "Scale must change the matrix supplied to geometry"
    );
    let source_point = [1.0, 0.0, 0.0];
    let before_x = before[0][0] * source_point[0] + before[0][3];
    let after_x = after[0][0] * source_point[0] + after[0][3];
    assert_ne!(before_x, after_x, "a nonzero local point must move");
    assert_eq!(
        after[0][0],
        before[0][0] * 2.0,
        "SetScale must change MakeMatrix's basis consumed by geometry"
    );
    assert_eq!(
        after[3], before[3],
        "SetScale preserves authored translation"
    );
    assert_eq!(
        pose::prepare_posed(&segments, root, mode, fixture_limits(), &scaled_pose)?.len(),
        1
    );
    Ok(())
}

fn background_root_package() -> io::Result<Vec<u8>> {
    let mut root = NodeSpec::new("Root", 1.0);
    root.position = [900.0, 800.0, 700.0];
    let mut child = NodeSpec::new("child", 1.0);
    child.position = [2.0, 3.0, 4.0];
    let mut package = build_package(&[root, child])?;
    let root = 32;
    package[root + 14] = 3;
    package[root + 15] = 0;
    put_u32(&mut package, root + 4, 0)?;
    put_u32(&mut package, root + NODE_SIZE + 4, 0)?;
    for node in [root, root + NODE_SIZE] {
        put_u32(&mut package, node + 0x60, 1.0_f32.to_bits())?;
        for axis in 0..3 {
            put_u32(&mut package, node + 0x74 + axis * 4, 1.0_f32.to_bits())?;
        }
    }
    Ok(package)
}

#[test]
fn background_root_position_reaches_static_geometry_without_changing_actor_root_semantics()
-> io::Result<()> {
    use lycoris_assets::transform::{ScaleFlagMode, translated_root};
    use lycoris_render::map_pose::sample_map_pose_with_objects_and_root_at_frame;
    let package = background_root_package()?;
    let segments = chain::segments(&package, 64)?;
    let tree = ssf::parse(&segments[0], 64, 64)?;
    let supplied = translated_root([-90.0, -80.0, -70.0])?;
    let published = sample_map_pose_with_objects_and_root_at_frame(
        &package,
        None,
        64,
        Default::default(),
        0.0,
        None,
        &[],
        Some((0, [11.0, 22.0, 33.0])),
    )?
    .unwrap();
    let geometry = pose::evaluate_tree_posed(
        &tree,
        segments[0].offset,
        supplied,
        ScaleFlagMode::ForceInherit,
        64,
        &published.pose,
    )?;
    let child = geometry[1].unwrap().world;
    assert_eq!([child[0][3], child[1][3], child[2][3]], [13.0, 25.0, 37.0]);
    let light_child = published.matrices[1].unwrap().world;
    assert_eq!(
        light_child, child,
        "geometry and prepared lighting use the same Root store"
    );
    let prepared = pose::prepare_posed(
        &segments,
        supplied,
        ScaleFlagMode::ForceInherit,
        fixture_limits(),
        &published.pose,
    )?;
    assert_eq!(prepared.len(), 1);
    assert_eq!(
        prepared[0].prepared.meshes[0].geometry.positions[0],
        [13.0, 25.0, 37.0]
    );
    let ordinary_actor = pose::evaluate_tree_posed(
        &tree,
        segments[0].offset,
        supplied,
        ScaleFlagMode::ForceInherit,
        64,
        &ScenePose::stored(),
    )?;
    let child = ordinary_actor[1].unwrap().world;
    assert_eq!(
        [child[0][3], child[1][3], child[2][3]],
        [-88.0, -77.0, -66.0]
    );
    Ok(())
}
