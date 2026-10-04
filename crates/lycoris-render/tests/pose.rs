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

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn real_jack_camera_alpha_zeroes_prepared_vertex_bytes() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let package = files.read(&"1207#0.3/1~0".parse()?)?;
    let segments = chain::segments(&package, 65536)?;
    let nodes = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .map(|segment| ssf::parse(segment, 65536, 65536).map(|tree| tree.nodes.len()))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .max()
        .unwrap_or(0);
    let mut posed = ScenePose::stored();
    posed.multiply_alpha(nodes, 0.0)?;
    let root = lycoris_assets::transform::translated_root([2242.0, -0.054_198_98, 19.0])?;
    let instances = pose::prepare_posed(
        &segments,
        root,
        lycoris_assets::transform::ScaleFlagMode::ForceInherit,
        lycoris_formats::model::Limits {
            records: 65536,
            vertices: 4 * 1024 * 1024,
            triangles: 4 * 1024 * 1024,
        },
        &posed,
    )?;
    let colours = instances
        .iter()
        .flat_map(|instance| &instance.prepared.meshes)
        .flat_map(|mesh| mesh.geometry.colours.iter().flatten())
        .collect::<Vec<_>>();
    assert!(!colours.is_empty());
    assert!(colours.iter().all(|colour| colour[3] == 0));
    for (tree_index, segment) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let prepared = scene::build_tree_posed(
            &package,
            &segments,
            tree_index,
            &BuildOptions {
                model_index: 1,
                ..BuildOptions::default()
            },
            &posed,
        )?;
        assert!(
            prepared
                .list
                .items
                .iter()
                .all(|item| { item.blend == lycoris_render::blend::BlendMode::Alpha }),
            "set extend transparent mode 2 must override every record ALPHA in tree at {}",
            segment.offset
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn effect_2408_frame_172_identifies_the_state1_billboard_stage() -> io::Result<()> {
    use lycoris_assets::transform::{NodeMatrices, ScaleFlagMode};
    use lycoris_engine::{
        actors::ActorId,
        animation_driver::{TRACK_NAME_BYTES, TrackPose},
        session::{ActorPosePresentation, PosePage, PublishedBillboardRotation, PublishedTrack},
    };
    use lycoris_formats::{source::DEFAULT_READ_LIMIT, source::open_source, vfs};
    use lycoris_render::published::PublishedActor;

    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let package = files.read(&"2408#0.1/1~0".parse()?)?;
    let clip_bytes = files.read(&"2408#5.1/2".parse()?)?;
    let segments = chain::segments(&package, 65536)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("2408#0.1 carries no FSS tree"))?;
    let tree = ssf::parse(tree_segment, 65536, 65536)?;
    let animation = fas::parse(&clip_bytes, 4096, fas::Limits::default())?
        .ok_or_else(|| other("2408#5.1/2 carries no HFAS"))?;
    assert_eq!(animation.duration, 196.0);
    assert_eq!(tree.nodes.len(), 6);
    assert_eq!(
        tree.nodes
            .iter()
            .map(|node| {
                node.name
                    .unwrap_or_default()
                    .split(|byte| *byte == 0)
                    .next()
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>(),
        [
            b"Root".as_slice(),
            b"movebox".as_slice(),
            b"P_throwdust01".as_slice(),
            b"light_circle01".as_slice(),
            b"P_upstar01".as_slice(),
            b"light_circle02".as_slice(),
        ]
    );
    let pose = ScenePose::sample_actor(&tree, tree_segment.offset, &animation, 172.0, false)?;
    assert_eq!(pose.refusals(), 0);
    for (node, expected_scale) in [(3usize, 0.971_934_8), (5usize, 0.921_013_24)] {
        assert_eq!(tree.nodes[node].attributes()? & 0x70, 0x30);
        let scale = pose
            .node(node)
            .scale
            .ok_or_else(|| io::Error::other(format!("effect node {node} has no sampled scale")))?;
        for lane in scale {
            assert!((lane - expected_scale).abs() <= 2.0e-7);
        }
    }
    let root = [
        [0.629_320_4, 0.0, -0.777_146, 116.0],
        [0.0, 1.0, 0.0, -163.0],
        [0.777_146, 0.0, 0.629_320_4, -97.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let worlds = pose::evaluate_tree_posed(
        &tree,
        tree_segment.offset,
        NodeMatrices {
            base: root,
            world: root,
        },
        ScaleFlagMode::ForceInherit,
        65536,
        &pose,
    )?;
    let pre_billboard = worlds[3]
        .ok_or_else(|| io::Error::other("effect node 3 world unresolved"))?
        .world;
    // Frame 172's uniform 0.9719348 scale multiplies the authored/root
    // 0.6293204 basis lane before the excluded billboard stage.
    assert!((pre_billboard[0][0] - 0.611_658_4).abs() <= 2.0e-6);
    assert!(
        (pre_billboard[0][0] - -0.917_338_3).abs() > 1.0,
        "State1's live matrix is post-billboard and must differ materially"
    );

    let camera_world = [
        [0.944_952_55, -0.094_545_47, -0.313_250_48, 172.0],
        [0.0, 0.957_345_2, -0.288_946_57, -115.0],
        [0.327_207_45, 0.273_040_77, 0.904_645_8, -371.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let camera = lycoris_engine::node_billboard::camera_euler(&camera_world);
    assert!((camera[0] - 0.293_126_29).abs() <= 2.0e-6);
    assert!((camera[1] - -0.333_346_75).abs() <= 2.0e-6);
    assert!(camera[2].abs() <= 2.0e-6);
    let live_local = lycoris_engine::dynamics::quaternion_rows(
        [0.029_724_035, -0.975_417_55, -0.143_088_28, 0.164_932_86],
        [0.0; 3],
    );
    let euler = lycoris_engine::node_billboard::matrix_to_euler(&live_local);
    assert!((euler[0] + camera[0]).abs() <= 2.0e-6);
    assert!((euler[1] - (camera[1] + lycoris_engine::node_billboard::PI)).abs() <= 2.0e-6);
    assert!((euler[2] - 0.011_267_54).abs() <= 2.0e-6);

    let named = |name: &[u8], pose: TrackPose| {
        let mut stored = [0u8; TRACK_NAME_BYTES];
        for (slot, byte) in stored.iter_mut().zip(name) {
            *slot = *byte;
        }
        PublishedTrack { name: stored, pose }
    };
    let billboard = |node: u32, name: &[u8], rotation: [f32; 4]| {
        let mut stored = [0u8; TRACK_NAME_BYTES];
        for (slot, byte) in stored.iter_mut().zip(name) {
            *slot = *byte;
        }
        PublishedBillboardRotation {
            node,
            name: stored,
            rotation,
        }
    };
    let composed = |frame: f32,
                    parent_rotation: [f32; 4],
                    circle_rotation: [f32; 4]|
     -> io::Result<Vec<Option<NodeMatrices>>> {
        let sampled =
            ScenePose::sample_actor(&tree, tree_segment.offset, &animation, frame, false)?;
        let tracks = vec![
            named(
                b"light_circle01",
                TrackPose {
                    scale: sampled.node(3).scale,
                    ..TrackPose::default()
                },
            ),
            named(
                b"light_circle02",
                TrackPose {
                    scale: sampled.node(5).scale,
                    ..TrackPose::default()
                },
            ),
        ];
        let published = ActorPosePresentation {
            actor: ActorId {
                index: 12,
                generation: 1,
            },
            clip: None,
            frame,
            blend: 0.0,
            refusals: 0,
            blended_channels: 0,
            unbound_channels: 0,
            cut_channels: 0,
            link_parents: Vec::new(),
            target_rolls: Vec::new(),
            tracks: PosePage::shared(tracks),
            object_colours: None,
            billboards: vec![
                billboard(1, b"movebox", parent_rotation),
                billboard(3, b"light_circle01", circle_rotation),
                billboard(5, b"light_circle02", circle_rotation),
            ],
            dynamics: Vec::new(),
            truncated: 0,
        };
        let (posed, _) = ScenePose::from_published(
            &tree,
            tree_segment.offset,
            &PublishedActor::from_pose(&published),
        )?;
        pose::evaluate_tree_posed(
            &tree,
            tree_segment.offset,
            NodeMatrices {
                base: root,
                world: root,
            },
            ScaleFlagMode::ForceInherit,
            65536,
            &posed,
        )
    };
    let parent_rotation = [0.0, -0.430_511_12, 0.0, 0.902_585_3];
    let cases = [
        (
            172.0,
            [0.029_724_035, -0.975_417_55, -0.143_088_28, 0.164_932_86],
            [
                (
                    3usize,
                    [
                        [-0.917_338_3, -0.102_234_505, 0.304_458_98, 98.360_3],
                        [-0.010_484_041, 0.930_417_9, 0.280_837_18, -179.271_09],
                        [-0.320_994_1, 0.261_777_58, -0.879_256_5, -46.057_78],
                        [0.0, 0.0, 0.0, 1.0],
                    ],
                ),
                (
                    5usize,
                    [
                        [-0.869_277_3, -0.096_878_25, 0.288_507_8, 99.060_875],
                        [-0.009_934_762_5, 0.881_671_6, 0.266_123_6, -178.624_88],
                        [-0.304_176_66, 0.248_062_58, -0.833_190_6, -48.081_005],
                        [0.0, 0.0, 0.0, 1.0],
                    ],
                ),
            ],
        ),
        (
            88.0,
            [0.003_226_420_8, -0.996_792, -0.013_365_037, 0.078_846_15],
            [
                (
                    3usize,
                    [
                        [-0.944_305_5, -0.008_165_788, 0.150_221_47, 107.296_486],
                        [-0.004_135_223_6, 0.955_852_9, 0.025_964_193, -164.504_3],
                        [-0.150_386_4, 0.024_991_179, -0.943_983_9, -42.307_613],
                        [0.0, 0.0, 0.0, 1.0],
                    ],
                ),
                (
                    5usize,
                    [
                        [-0.926_615_8, -0.008_012_817, 0.147_407_35, 107.345_28],
                        [-0.004_057_758, 0.937_946_9, 0.025_477_804, -164.495_86],
                        [-0.147_569_2, 0.024_523_018, -0.926_300_17, -42.614_277],
                        [0.0, 0.0, 0.0, 1.0],
                    ],
                ),
            ],
        ),
    ];
    for (frame, circle_rotation, expected) in cases {
        let worlds = composed(frame, parent_rotation, circle_rotation)?;
        for (node, expected) in expected {
            let actual = worlds[node]
                .ok_or_else(|| io::Error::other(format!("node {node} unresolved")))?
                .world;
            for row in 0..4 {
                for lane in 0..4 {
                    assert!(
                        (actual[row][lane] - expected[row][lane]).abs() <= 3.0e-4,
                        "frame {frame} node {node} [{row}][{lane}] {} != {}",
                        actual[row][lane],
                        expected[row][lane]
                    );
                }
            }
        }
    }
    eprintln!(
        "effect2408 USA model={} clip={} final composed matrices match Debug State1 and Effect states with compensation parent",
        lycoris_core::sha256::Sha256::digest_hex(&package),
        lycoris_core::sha256::Sha256::digest_hex(&clip_bytes)
    );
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
    fn with_slot(mut self, slot: u8, axis: u8) -> Self {
        self.slot = slot;
        self.axis = axis;
        self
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

const NO_OP: i16 = 28;

const MORPH: i16 = 62;

const UV_SHIFT_U: i16 = 249;

const UV_SHIFT_V: i16 = 252;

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

#[test]
fn an_alpha_rate_of_one_does_not_extend_transparency() -> io::Result<()> {
    let nodes = [NodeSpec::new("plane", 1.0)];
    let tracks = [TrackSpec {
        name: "plane",
        channels: vec![ChannelSpec::float(ALPHA_RATE, &[(0.0, 1.0)])],
    }];
    let (pose, prepared) = posed(&nodes, &tracks, 0.0, &BuildOptions::default())?;
    assert!(!pose.node(0).extends_transparent());
    assert_eq!(prepared.list.items[0].bucket, bucket::UNSORTED_DEFAULT);
    assert_eq!(prepared.list.items[0].colour_sum, 12.0);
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
fn an_unbound_track_is_reported() -> io::Result<()> {
    let nodes = [NodeSpec::new("plane", 0.0)];
    let tracks = [TrackSpec {
        name: "absent",
        channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
    }];
    let (pose, prepared) = posed(&nodes, &tracks, 0.0, &BuildOptions::default())?;
    assert_eq!(pose.bindings()[0].node, None);
    assert_eq!(pose.diagnostics().len(), 1);
    assert!(prepared.list.items.is_empty());
    Ok(())
}

#[test]
fn a_node_whose_stored_hash_disagrees_is_not_matched() -> io::Result<()> {
    let nodes = [NodeSpec {
        name_hash: Some(0x1234_5678),
        ..NodeSpec::new("plane", 0.0)
    }];
    let tracks = [TrackSpec {
        name: "plane",
        channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
    }];
    let (pose, prepared) = posed(&nodes, &tracks, 0.0, &BuildOptions::default())?;
    assert_eq!(pose.bindings()[0].node, None);
    assert!(prepared.list.items.is_empty());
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

/// A pose resolved against one tree is not applied to a different tree of the
/// same package.
#[test]
fn a_pose_is_refused_for_a_tree_it_was_not_resolved_against() -> io::Result<()> {
    let nodes = [NodeSpec::new("plane", 0.0)];
    let package = build_package(&nodes)?;
    let segments = chain::segments(&package, 64)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("fixture has no tree"))?;
    let tree = ssf::parse(tree_segment, 64, 64)?;
    let animation_package = build_animation(&[TrackSpec {
        name: "plane",
        channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
    }])?;
    let animation = fas::parse(&animation_package, 64, fas::Limits::default())?
        .ok_or_else(|| other("fixture animation has no HFAS"))?;
    // Resolved against an offset no segment of this package has.
    let pose = ScenePose::sample(&tree, tree_segment.offset + 0x1000, &animation, 0.0, false)?;
    assert!(!pose.applies_to(tree_segment.offset));
    let prepared =
        scene::build_package_posed(&package, &segments, &BuildOptions::default(), &pose)?;
    assert!(
        prepared.list.items.is_empty(),
        "the stored pose still hides"
    );
    assert!(prepared.raised_by_pose.is_empty());
    Ok(())
}

/// The stored pose changes nothing: `build_package` and `build_package_posed`
/// with [`ScenePose::stored`] are the same build.
#[test]
fn the_stored_pose_is_the_identity() -> io::Result<()> {
    let nodes = [NodeSpec::new("plane", 1.0)];
    let package = build_package(&nodes)?;
    let segments = chain::segments(&package, 64)?;
    let options = BuildOptions::default();
    let plain = scene::build_package(&package, &segments, &options)?;
    let stored = scene::build_package_posed(&package, &segments, &options, &ScenePose::stored())?;
    assert_eq!(plain.list.items.len(), stored.list.items.len());
    assert_eq!(
        plain.list.items[0].colour_sum,
        stored.list.items[0].colour_sum
    );
    assert_eq!(plain.list.items[0].bucket, stored.list.items[0].bucket);
    assert!(stored.raised_by_pose.is_empty());
    Ok(())
}

/// A non-zero node `+0x18` shares only the renderer. Geometry and immutable
/// vertex data come from the source node, while final placement and attachment
/// identity remain the instance's own.
#[test]
fn spf_reference_geometry_uses_the_instance_world() -> io::Result<()> {
    let mut root = NodeSpec::new("root_mesh", 1.0);
    root.position = [0.0, 0.0, 0.0];
    let mut source = NodeSpec::new("tree_source", 1.0);
    source.colour = [11, 22, 33, 44];
    source.position = [10.0, 0.0, 0.0];
    let mut instance = NodeSpec::new("tree_instance", 1.0);
    instance.colour = [201, 202, 203, 204];
    instance.position = [123.0, 0.0, 0.0];
    instance.spf_source = Some(1);
    let package = build_package(&[root, source, instance])?;
    let segments = chain::segments(&package, 64)?;
    let instances = pose::prepare_posed(
        &segments,
        lycoris_assets::transform::translated_root([0.0; 3])?,
        lycoris_assets::transform::ScaleFlagMode::Authored,
        fixture_limits(),
        &ScenePose::stored(),
    )?;
    let clone = instances
        .iter()
        .find(|candidate| {
            candidate
                .attachment
                .is_some_and(|attachment| attachment.node == 2)
        })
        .ok_or_else(|| other("SPF reference produced no instance geometry"))?;
    assert_eq!(clone.segment_index, 2, "node 1 owns package segment 2");
    let mesh = clone
        .prepared
        .meshes
        .first()
        .ok_or_else(|| other("SPF reference produced no mesh"))?;
    assert_eq!(
        mesh.geometry
            .colours
            .as_ref()
            .and_then(|colours| colours.first())
            .copied(),
        Some([11, 22, 33, 44]),
        "vertex data comes from the renderer source"
    );
    assert_eq!(mesh.geometry.positions[0], [123.0, 0.0, 0.0]);
    Ok(())
}

/// Title-card nodes begin hidden and all four become visible at frame 45. Requires
/// LYCORIS_GAME_PATH.
#[test]
fn title_card_2279_is_built_only_once_its_animation_raises_it() -> io::Result<()> {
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
    let package = vfs.read(&"2279#0.1/1~0".parse()?)?;
    let segments = chain::segments(&package, 4096)?;

    let options = BuildOptions {
        specified_camera: Some(false),
        ..BuildOptions::default()
    };

    let stored = scene::build_package(&package, &segments, &options)?;
    assert!(
        stored.list.items.is_empty(),
        "every node of this title card is hidden by its stored visibility"
    );
    assert_eq!(stored.hidden_at_spawn.len(), 4);

    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("2279 carries no FSS tree"))?;
    let tree = ssf::parse(tree_segment, 65536, 65536)?;
    let animation_package = vfs.read(&"2279#5.1/2".parse()?)?;
    let animation = fas::parse(&animation_package, 4096, fas::Limits::default())?
        .ok_or_else(|| other("2279#5.1/2 carries no HFAS"))?;
    let pose = ScenePose::sample(&tree, tree_segment.offset, &animation, 45.0, false)?;
    assert_eq!(pose.refusals(), 0);
    assert_eq!(pose.bindings().len(), 5);
    assert!(
        pose.bindings().iter().all(|binding| binding.node.is_some()),
        "every track of this package names a node of the tree"
    );

    let prepared = scene::build_package_posed(&package, &segments, &options, &pose)?;
    assert!(prepared.hidden_at_spawn.is_empty());
    assert_eq!(prepared.raised_by_pose.len(), 4);
    let names: Vec<Option<&str>> = prepared
        .list
        .items
        .iter()
        .map(|item| item.name.as_deref())
        .collect();
    assert_eq!(
        names,
        vec![
            Some("logoback#0"),
            Some("Plane01#0"),
            Some("Plane02#0"),
            Some("Plane03#0")
        ]
    );
    // Every node of a title card carries `+0x8C` bit 0, so all four are drawn
    // through the second camera.
    assert!(prepared.list.items.iter().all(|item| item.screen_locked));
    assert!(
        prepared
            .list
            .items
            .iter()
            .all(|item| item.bucket == bucket::SCREEN_LOCKED)
    );
    // Posed colour sums, to three places. These are a **change detector**: the
    // legacy `render_baseline.json` records the same four numbers for this
    // entry, and this test fails if either side moves.
    let sums: Vec<f64> = prepared
        .list
        .items
        .iter()
        .map(|item| (item.colour_sum * 1000.0).round() / 1000.0)
        .collect();
    assert_eq!(sums, vec![57.0, 136.405, 104.358, 31.591]);
    Ok(())
}

// ---------------------------------------------------------------------------
// The node set: one tree per handler
// ---------------------------------------------------------------------------

#[test]
fn a_pose_binds_one_tree_of_a_multi_tree_package_and_no_other() -> io::Result<()> {
    let body = [
        NodeSpec::new("Bip01 Head", 1.0),
        NodeSpec::new("j_body", 1.0),
    ];
    let face = [NodeSpec::new("MorphObject", 1.0)];
    let tracks = [
        TrackSpec {
            name: "Bip01 Head",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
        },
        TrackSpec {
            name: "MorphObject",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 0.25)])],
        },
        TrackSpec {
            name: "j_body",
            channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 0.5)])],
        },
    ];

    let (_, first) = posed_tree(&[&body, &face], 0, &tracks, 0.0)?;
    assert_eq!(first.unbound_tracks(), 1);
    assert_eq!(
        first
            .bindings()
            .iter()
            .map(|binding| binding.node)
            .collect::<Vec<_>>(),
        vec![Some(0), None, Some(1)]
    );
    assert_eq!(first.node(0).visibility, Some(1.0));
    assert_eq!(first.node(1).visibility, Some(0.5));

    let (_, second) = posed_tree(&[&body, &face], 1, &tracks, 0.0)?;
    assert_eq!(second.unbound_tracks(), 2);
    assert_eq!(second.node(0).visibility, Some(0.25));
    Ok(())
}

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
fn the_binding_cursor_is_reported_and_resumes() -> io::Result<()> {
    let nodes = [
        NodeSpec::new("Box25", 1.0),
        NodeSpec::new("other", 1.0),
        NodeSpec::new("Box25", 1.0),
    ];
    let package = build_package(&nodes)?;
    let segments = chain::segments(&package, 64)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("fixture has no tree"))?;
    let tree = ssf::parse(tree_segment, 64, 64)?;
    let animation_package = build_animation(&[TrackSpec {
        name: "other",
        channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
    }])?;
    let animation = fas::parse(&animation_package, 64, fas::Limits::default())?
        .ok_or_else(|| other("fixture animation has no HFAS"))?;
    let first = pose::bind_tracks_cached(&tree, &animation, 0)?;
    assert_eq!(first.tracks[0].node, Some(1));
    assert_eq!(first.cursor, 1);

    // A second clip bound against the same handler starts at 1, so a `Box25`
    // track now reaches node 2 rather than node 0.
    let second_package = build_animation(&[TrackSpec {
        name: "Box25",
        channels: vec![ChannelSpec::float(VISIBILITY, &[(0.0, 1.0)])],
    }])?;
    let second_animation = fas::parse(&second_package, 64, fas::Limits::default())?
        .ok_or_else(|| other("fixture animation has no HFAS"))?;
    let second = pose::bind_tracks_cached(&tree, &second_animation, first.cursor)?;
    assert_eq!(second.tracks[0].node, Some(2));
    assert_eq!(second.cursor, 2);

    // A fresh handler starts at zero and lands on node 0 instead.
    let fresh = pose::bind_tracks_cached(&tree, &second_animation, 0)?;
    assert_eq!(fresh.tracks[0].node, Some(0));
    Ok(())
}

#[test]
fn a_type_28_channel_is_the_engines_own_no_op() -> io::Result<()> {
    let nodes = [NodeSpec::new("BustupBase", 1.0)];
    let tracks = [TrackSpec {
        name: "BustupBase",
        // Jack's own type-28 channel: slot 10, axis 0.
        channels: vec![ChannelSpec::float(NO_OP, &[(0.0, 3.0), (10.0, 7.0)]).with_slot(10, 0)],
    }];
    let (pose, _) = posed(&nodes, &tracks, 0.0, &BuildOptions::default())?;
    let posed_node = pose.node(0);
    assert_eq!(posed_node.visibility, None);
    assert_eq!(posed_node.texture_shift, [None; 4]);
    assert!(pose.morph_writes().is_empty());
    let note = pose
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.type_id == Some(NO_OP))
        .ok_or_else(|| other("no diagnostic for type 28"))?;
    assert!(
        note.message.contains("default branch") && note.message.contains("writes nothing"),
        "{}",
        note.message
    );
    assert!(
        note.message.contains("section marker"),
        "a slot-10 axis-0 channel is the one get controller interface(obj, 10, 0) reads: {}",
        note.message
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

/// A morph channel whose parameter block is too short to hold the target word
/// is reported rather than guessed at.
#[test]
fn a_morph_channel_without_its_parameter_word_is_reported() -> io::Result<()> {
    let nodes = [NodeSpec::new("MorphObject", 1.0)];
    let tracks = [TrackSpec {
        name: "MorphObject",
        // No `with_morph_target`, so `+0x0D` is not 2 and the record carries no
        // parameter block at all.
        channels: vec![ChannelSpec::float(MORPH, &[(0.0, 25.0)])],
    }];
    let (pose, _) = posed(&nodes, &tracks, 0.0, &BuildOptions::default())?;
    assert!(pose.morph_writes().is_empty());
    let note = pose
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.type_id == Some(MORPH))
        .ok_or_else(|| other("no diagnostic for a parameterless morph channel"))?;
    assert!(
        note.message
            .contains("parameter block is shorter than the morph-target word"),
        "{}",
        note.message
    );
    Ok(())
}

#[test]
fn the_uv_shift_handlers_write_their_own_lanes() -> io::Result<()> {
    let nodes = [NodeSpec::new("MorphObject", 1.0)];
    let tracks = [TrackSpec {
        name: "MorphObject",
        channels: vec![
            ChannelSpec::float(UV_SHIFT_U, &[(0.0, 0.0), (10.0, 1.0)]).with_slot(0x6e, 0),
            ChannelSpec::float(UV_SHIFT_V, &[(0.0, 0.0), (10.0, -2.0)]).with_slot(0x6f, 0),
            // 250 is the second id of the `+0x7D0` group and 258 the first of
            // `+0x7DC`; both are class `f`, like 249 and 252 (251 and 254 are
            // the `F` variants and would need a Hermite key block).
            ChannelSpec::float(250, &[(0.0, 0.25), (10.0, 0.25)]),
            ChannelSpec::float(258, &[(0.0, 4.0), (10.0, 4.0)]),
        ],
    }];
    let (pose, _) = posed(&nodes, &tracks, 5.0, &BuildOptions::default())?;
    // Channel order decides the lane: 250 runs after 249 and wins `+0x7D0`.
    assert_eq!(
        pose.node(0).texture_shift,
        [Some(0.25), Some(-1.0), None, Some(4.0)]
    );
    assert!(
        pose.diagnostics()
            .iter()
            .all(|diagnostic| !matches!(diagnostic.type_id, Some(249..=260)))
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The live handler table
// ---------------------------------------------------------------------------

/// EE physical RAM as `eeMemory.bin` stores it. Bounded, no panics.
struct Ram(Vec<u8>);
impl Ram {
    fn word(&self, address: u32) -> io::Result<u32> {
        let base = (address & 0x01FF_FFFF) as usize;
        let bytes = self
            .0
            .get(base..base + 4)
            .ok_or_else(|| other("address past EE RAM"))?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn byte(&self, address: u32) -> io::Result<u8> {
        self.0
            .get((address & 0x01FF_FFFF) as usize)
            .copied()
            .ok_or_else(|| other("address past EE RAM"))
    }

    fn node_name(&self, record: u32) -> io::Result<Vec<u8>> {
        let base = (record & 0x01FF_FFFF) as usize;
        let offset = {
            let bytes = self
                .0
                .get(base + 2..base + 4)
                .ok_or_else(|| other("node record past EE RAM"))?;
            usize::from(u16::from_le_bytes([bytes[0], bytes[1]]))
        };
        Ok(self
            .0
            .get(base + offset..base + offset + 16)
            .ok_or_else(|| other("node name past EE RAM"))?
            .to_vec())
    }
}

#[test]
fn jacks_live_handler_table_is_his_packages_own_tree() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    const GP_CHARA_MANAGER: u32 = 0x003B_2CF8;

    const SSF_HANDLER2_VT: u32 = 0x0016_2770;

    let Some(memory) = super::common::reference_memory("map-312-day")? else {
        return Ok(());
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
    let ram = Ram(memory);

    let manager = ram.word(GP_CHARA_MANAGER)?;
    let character = ram.word(manager + 0x14)?;
    assert_eq!(
        ram.word(character)?,
        1,
        "slot 0 of this state is character number 1, Jack"
    );
    assert_eq!(ram.byte(character + 8)?, 1, "modelling member 1");
    let handler = ram.word(character + 0x58)?;
    assert_eq!(
        ram.word(handler)?,
        SSF_HANDLER2_VT,
        "character+0x58 is a ssf handler2"
    );

    let table = ram.word(handler + 0x18)?;
    let count = ram.word(ram.word(handler + 0x20)? + 4)?;
    let mut live = Vec::new();
    for index in 0..count {
        let entry = table + 16 * index;
        let record = ram.word(entry + 0x0c)?;
        assert_ne!(record, 0, "entry {index} has no node record");
        assert_ne!(ram.word(entry + 8)?, 0, "entry {index} has no object");
        live.push((ram.node_name(record)?, ram.word(record + 0x84)?, record));
    }

    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let package = vfs.read(&"1207#0.1/1~0".parse()?)?;
    let segments = chain::segments(&package, 4096)?;
    let tree_segments: Vec<_> = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .collect();
    assert_eq!(
        tree_segments.len(),
        1,
        "a character package carries exactly one tree, which is what one handler covers"
    );
    let tree_segment = tree_segments[0];
    let tree = ssf::parse(tree_segment, 65536, 65536)?;

    // Same count, same names, same order, same stored hashes — one entry per
    // node of this one segment, and nothing merged in.
    assert_eq!(usize::try_from(count).map_err(io::Error::other)?, 103);
    assert_eq!(tree.nodes.len(), 103);
    for (index, (name, hash, _)) in live.iter().enumerate() {
        let node = tree
            .nodes
            .get(index)
            .ok_or_else(|| other("live table is longer than the tree"))?;
        assert_eq!(
            node.name.map(<[u8]>::to_vec),
            Some(name.clone()),
            "node {index}"
        );
        let stored = node
            .data
            .get(0x84..0x88)
            .ok_or_else(|| other("node record has no stored hash"))?;
        assert_eq!(
            u32::from_le_bytes([stored[0], stored[1], stored[2], stored[3]]),
            *hash,
            "node {index} name hash"
        );
    }
    // Every record lies inside that one segment and they ascend in file order,
    // which is the shape a merge would break.
    let records: Vec<u32> = live.iter().map(|(_, _, record)| *record).collect();
    assert!(records.windows(2).all(|pair| pair[0] < pair[1]));
    let first = records.first().copied().unwrap_or_default();
    let last = records.last().copied().unwrap_or_default();
    assert!(
        usize::try_from(last - first).map_err(io::Error::other)? < tree_segment.data.len(),
        "the whole table spans less than the one FSS segment"
    );

    // The clip Map 312's Jack is running (console-compare.md wave 3).
    let animation_package = vfs.read(&"1207#1.1/2".parse()?)?;
    let animation = fas::parse(&animation_package, 4096, fas::Limits::default())?
        .ok_or_else(|| other("1207#1.1/2 carries no HFAS"))?;
    assert_eq!(animation.tracks.len(), 105);
    let channels: usize = animation
        .tracks
        .iter()
        .map(|track| track.channels.len())
        .sum();

    assert_eq!(channels, 221);

    let pose = ScenePose::sample(&tree, tree_segment.offset, &animation, 0.0, false)?;
    assert_eq!(pose.refusals(), 0);

    assert_eq!(pose.unbound_tracks(), 35);
    let unbound: Vec<String> = pose
        .bindings()
        .iter()
        .filter(|binding| binding.node.is_none())
        .filter_map(|binding| animation.tracks.get(binding.track))
        .map(|track| String::from_utf8_lossy(track.name_bytes()).into_owned())
        .collect();
    assert_eq!(unbound.len(), 35);
    assert_eq!(unbound.first().map(String::as_str), Some("DummyBoxs01"));
    assert_eq!(unbound.last().map(String::as_str), Some("JBA_body"));
    assert!(
        unbound.iter().all(|name| {
            !tree.nodes.iter().any(|node| {
                node.name
                    .is_some_and(|stored| stored.starts_with(name.as_bytes()))
            })
        }),
        "every remaining name is genuinely absent from the tree"
    );

    // The handler's live cursor is where a pass started at zero ends.
    assert_eq!(
        u32::try_from(pose.cursor()).map_err(io::Error::other)?,
        ram.word(handler + 0x94)?
    );

    // The eleven scalar channels that had no destination: eight morph writes,
    // two UV-shift lanes, one engine no-op.
    assert_eq!(pose.morph_writes().len(), 8);
    assert_eq!(
        pose.morph_writes()
            .iter()
            .map(|write| write.target_id)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 4, 6, 7, 8, 9]
    );
    let morph_node = pose
        .morph_writes()
        .first()
        .ok_or_else(|| other("no morph write"))?
        .node;
    assert_eq!(
        tree.nodes
            .get(morph_node)
            .and_then(|node| node.name)
            .map(|name| String::from_utf8_lossy(name).into_owned()),
        Some("MorphObject\0\0\0\0\0".to_owned())
    );
    assert_eq!(
        pose.node(morph_node)
            .texture_shift
            .iter()
            .filter(|lane| lane.is_some())
            .count(),
        2
    );
    let no_ops = pose
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.type_id == Some(28))
        .count();
    assert_eq!(no_ops, 1);
    // Nothing is left claiming an untranscribed handler.
    let untranscribed: Vec<&str> = pose
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.message.contains("is not transcribed"))
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert!(untranscribed.is_empty(), "{untranscribed:?}");
    Ok(())
}

#[test]
fn jacks_event_clip_binds_the_same_way_on_his_other_model() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    const GP_CHARA_MANAGER: u32 = 0x003B_2CF8;
    const SSF_HANDLER2_VT: u32 = 0x0016_2770;

    const CONTROL_STRIDE: u32 = 20;

    let Some(memory) = super::common::reference_memory("map-006-event")? else {
        return Ok(());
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
    let ram = Ram(memory);

    let character = ram.word(ram.word(GP_CHARA_MANAGER)? + 0x14)?;
    assert_eq!(ram.word(character)?, 1, "slot 0 is Jack");
    assert_eq!(ram.byte(character + 8)?, 43, "modelling member 43");
    let handler = ram.word(character + 0x58)?;
    assert_eq!(ram.word(handler)?, SSF_HANDLER2_VT);

    let table = ram.word(handler + 0x18)?;
    let count = ram.word(ram.word(handler + 0x20)? + 4)?;
    let mut live = Vec::new();
    for index in 0..count {
        let record = ram.word(table + 16 * index + 0x0c)?;
        assert_ne!(record, 0, "entry {index} has no node record");
        live.push(ram.node_name(record)?);
    }

    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let package = vfs.read(&"1207#0.43/1~0".parse()?)?;
    let segments = chain::segments(&package, 4096)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("1207#0.43 carries no FSS tree"))?;
    let tree = ssf::parse(tree_segment, 65536, 65536)?;
    assert_eq!(tree.nodes.len(), live.len());
    for (index, name) in live.iter().enumerate() {
        assert_eq!(
            tree.nodes.get(index).and_then(|node| node.name),
            Some(name.as_slice()),
            "node {index}"
        );
    }

    let animation_package = vfs.read(&"1207#5.154/40".parse()?)?;
    let animation = fas::parse(&animation_package, 4096, fas::Limits::default())?
        .ok_or_else(|| other("1207#5.154/40 carries no HFAS"))?;
    let pose = ScenePose::sample(&tree, tree_segment.offset, &animation, 0.0, false)?;

    let controller = ram.word(ram.word(character + 0x74)? + 0x94)?;
    let entries = ram.word(controller + 0x38)?;
    let array = ram.word(controller + 0x40)?;
    let channels: u32 = u32::try_from(
        animation
            .tracks
            .iter()
            .map(|track| track.channels.len())
            .sum::<usize>(),
    )
    .map_err(io::Error::other)?;
    assert_eq!(entries, channels, "one CONTROLLIST slot per file channel");
    let mut null_slots = 0u32;
    for index in 0..entries {
        if ram.word(array + CONTROL_STRIDE * index + 4)? == 0 {
            null_slots += 1;
        }
    }
    let unbound_channels: usize = pose
        .bindings()
        .iter()
        .filter(|binding| binding.node.is_none())
        .filter_map(|binding| animation.tracks.get(binding.track))
        .map(|track| track.channels.len())
        .sum();
    assert_eq!(
        u32::try_from(unbound_channels).map_err(io::Error::other)?,
        null_slots,
        "this crate's unbound tracks account for exactly the engine's null slots"
    );
    assert_eq!(pose.unbound_tracks(), 31);
    assert_eq!(null_slots, 62);
    assert_eq!(
        u32::try_from(pose.cursor()).map_err(io::Error::other)?,
        ram.word(handler + 0x94)?
    );
    // The same eleven-channel family: eight morph targets and the two UV lanes,
    // on this model as on the field one.
    assert_eq!(pose.morph_writes().len(), 8);
    Ok(())
}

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

/// `model::prepare` and `model::unpack` + `Unpacked::to_prepared` are the same
/// decode: the second is what a retained unpack replays, and a caller copying
/// out of one must get what decoding again would have given — the budget
/// refusals included.
#[test]
fn an_unpack_replays_the_whole_prepared_model() -> io::Result<()> {
    use lycoris_formats::{fps, model};
    let package = build_package(&[NodeSpec::new("Box01", 1.0)])?;
    let segments = chain::segments(&package, 64)?;
    let mesh = segments
        .iter()
        .find(|segment| segment.magic == *b"FPS\0")
        .ok_or_else(|| other("fixture has no FPS"))?;
    let profile = fps::Record::polygon_vif_profile();
    let direct = model::prepare(
        mesh,
        fps::POSITION_DIVISOR,
        profile.clone(),
        fixture_limits(),
    )?;
    let unpacked = model::unpack(mesh, fps::POSITION_DIVISOR, profile, fixture_limits())?;
    let copied = unpacked.to_prepared(mesh)?;
    let describe = |prepared: &model::Prepared<'_>| {
        format!(
            "{:?}|{:?}|{:?}",
            prepared
                .meshes
                .iter()
                .map(|mesh| (
                    mesh.material,
                    mesh.geometry.record_offset,
                    mesh.geometry
                        .positions
                        .iter()
                        .map(|value| value.map(f32::to_bits))
                        .collect::<Vec<_>>(),
                    mesh.geometry.triangles.clone(),
                    mesh.geometry.colours.clone(),
                ))
                .collect::<Vec<_>>(),
            prepared
                .materials
                .iter()
                .map(|record| (record.offset, record.texture))
                .collect::<Vec<_>>(),
            prepared.outgoing,
        )
    };
    assert_eq!(describe(&copied), describe(&direct));
    assert_eq!(unpacked.records(), direct.meshes.len());
    assert_eq!(
        unpacked.vertices(),
        direct
            .meshes
            .iter()
            .map(|mesh| mesh.geometry.positions.len())
            .sum::<usize>()
    );
    assert!(unpacked.retained_bytes() > 0);
    assert!(unpacked.fits(fixture_limits()).is_ok());
    let starved = model::Limits {
        records: 64,
        vertices: 0,
        triangles: 1024,
    };
    // Both refuse the starved ceiling. They do not agree on the *message*, and
    // the doc says why: `prepare` never reaches its own `checked_sub`, because
    // the record's position packet is refused against the remaining budget
    // first. What matters, and is checked, is that neither hands the caller
    // geometry its ceiling forbids.
    assert_eq!(
        unpacked
            .fits(starved)
            .err()
            .map(|error| error.to_string())
            .as_deref(),
        Some("model vertex budget exceeded")
    );
    assert!(
        model::prepare(
            mesh,
            fps::POSITION_DIVISOR,
            fps::Record::polygon_vif_profile(),
            starved
        )
        .is_err()
    );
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
fn real_500_record_skin_stream_census() -> io::Result<()> {
    use lycoris_formats::{
        fps, model,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    for address in [
        "1207#0.43/1~0",
        "1486#0.1/1~0",
        "1218#0.1/1~0",
        "1209#0.1/1~0",
        "1294#0.1/1~0",
        "1241#0.1/1~0",
        "1215#0.1/1~0",
        "1226#0.1/1~0",
    ] {
        let package = files.read(&address.parse()?)?;
        let segments = chain::segments(&package, 65536)?;
        let mut decoded = 0usize;
        let mut mismatched = 0usize;
        for fss in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
            let tree = ssf::parse(fss, 65536, 65536)?;
            let hierarchy = tree.hierarchy()?;
            for (index, node) in tree.nodes.iter().enumerate() {
                if !matches!(node.category(), 0 | 2) || node.node_type() != 1 {
                    continue;
                }
                let Some(fps_index) = node.referenced_segment(&segments)? else {
                    continue;
                };
                let Some(modifier) =
                    tree.nodes
                        .iter()
                        .enumerate()
                        .find_map(|(child, candidate)| {
                            (hierarchy.parents.get(child).copied().flatten() == Some(index)
                                && candidate.node_type() == 0x40)
                                .then_some(candidate)
                        })
                else {
                    continue;
                };
                let idom_index = modifier
                    .referenced_segment(&segments)?
                    .ok_or_else(|| other("physique attachment missing"))?;
                let header =
                    lycoris_formats::physique::parse_header(&segments[idom_index], 65536, 65536)?;
                let blocks = header.influence_blocks(4 * 1024 * 1024, 16 * 1024 * 1024)?;
                let fps_segment = &segments[fps_index];
                let records = fps::records(fps_segment, 65536)?;
                let prepared = model::prepare(
                    fps_segment,
                    fps::POSITION_DIVISOR,
                    fps::Record::polygon_vif_profile(),
                    model::Limits {
                        records: 65536,
                        vertices: 4 * 1024 * 1024,
                        triangles: 4 * 1024 * 1024,
                    },
                )?;
                for ((record, mesh), block) in records.iter().zip(&prepared.meshes).zip(&blocks) {
                    let Some(skin) =
                        record.record_skin(fps_segment.data, mesh.geometry.positions.len())?
                    else {
                        continue;
                    };
                    decoded += 1;
                    let idom_slots = block.bone_slots(header.bone_nodes.len())?;
                    for (vertex, range) in block.vertices.iter().enumerate() {
                        let mut slots = [0usize; 2];
                        let mut weights = [0.0f32; 2];
                        for (influence, at) in range.clone().enumerate().take(2) {
                            slots[influence] = idom_slots[at];
                            weights[influence] = block.effective_weight(vertex, influence)?;
                        }
                        if range.len() > 2
                            || skin.slots[vertex] != slots
                            || skin.weights[vertex] != weights
                        {
                            mismatched += 1;
                        }
                    }
                }
            }
        }
        println!("{address}: decoded records {decoded}, mismatched vertices {mismatched}");
        assert!(decoded > 0, "{address} must exercise record skinning");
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
fn script_visibility_enables_the_gate_for_unflagged_meshes() -> io::Result<()> {
    let nodes = [NodeSpec {
        render_flags: 0,
        ..NodeSpec::new("plane", 1.0)
    }];
    let package = build_package(&nodes)?;
    let segments = chain::segments(&package, 64)?;
    let options = BuildOptions::default();
    let mut pose = ScenePose::stored();
    assert_eq!(
        scene::build_package_posed(&package, &segments, &options, &pose)?
            .list
            .items
            .len(),
        1
    );
    pose.set_node_visibilities(1, [(0, 0.0)])?;
    assert!(
        scene::build_package_posed(&package, &segments, &options, &pose)?
            .list
            .items
            .is_empty()
    );
    let hidden = pose.paint_identity();
    pose.set_node_visibilities(1, [(0, 1.0)])?;
    assert_ne!(hidden, pose.paint_identity());
    assert_eq!(
        scene::build_package_posed(&package, &segments, &options, &pose)?
            .list
            .items
            .len(),
        1
    );
    Ok(())
}

#[test]
fn command32_scale_changes_evaluated_render_matrix() -> io::Result<()> {
    let mut package = build_package(&[NodeSpec::new("scaled_mesh", 1.0)])?;
    // This fixture's general-purpose nodes leave pivot lanes zero. Give this
    // node the native identity pivot so its ordinary local scale reaches world.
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

#[test]
fn background_root_saf_overrides_position_after_the_native_store_and_changes_geometry_identity()
-> io::Result<()> {
    use lycoris_assets::transform::{ScaleFlagMode, translated_root};
    use lycoris_render::map_pose::{pose_digest, sample_map_pose_with_objects_and_root_at_frame};
    let package = background_root_package()?;
    let segments = chain::segments(&package, 64)?;
    let tree = ssf::parse(&segments[0], 64, 64)?;
    for (channels, expected) in [
        (
            vec![ChannelSpec::float(10, &[(0.0, 91.0)]).with_slot(0, 1)],
            [11.0, 91.0, 33.0],
        ),
        (
            vec![ChannelSpec::vector(POSITION, &[(0.0, [7.0, 8.0, 9.0])])],
            [7.0, 8.0, 9.0],
        ),
    ] {
        let animation = build_animation(&[TrackSpec {
            name: "Root",
            channels,
        }])?;
        let published = sample_map_pose_with_objects_and_root_at_frame(
            &package,
            Some(&animation),
            64,
            Default::default(),
            0.0,
            Some(0.0),
            &[],
            Some((0, [11.0, 22.0, 33.0])),
        )?
        .unwrap();
        let worlds = pose::evaluate_tree_posed(
            &tree,
            segments[0].offset,
            translated_root([0.0; 3])?,
            ScaleFlagMode::ForceInherit,
            64,
            &published.pose,
        )?;
        let root = worlds[0].unwrap().world;
        assert_eq!([root[0][3], root[1][3], root[2][3]], expected);
        let child = worlds[1].unwrap().world;
        assert_eq!(
            [child[0][3], child[1][3], child[2][3]],
            [expected[0] + 2.0, expected[1] + 3.0, expected[2] + 4.0]
        );
        let unmarked = ScenePose::from_set_positions(segments[0].offset, &[(0, expected)])?;
        assert_ne!(pose_digest(&published.pose), pose_digest(&unmarked));
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn usa_arena241_background_root_store_reaches_original_geometry() -> io::Result<()> {
    use lycoris_assets::transform::{ScaleFlagMode, translated_root};
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    use lycoris_render::map_pose::sample_map_pose_with_objects_and_root_at_frame;
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| other("USA source required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let archive = lycoris_assets::map_archive::PreparedMapArchive::load(
        source.as_ref(),
        241,
        128 * 1024 * 1024,
    )?
    .ok_or_else(|| other("USA arena241 archive missing"))?;
    let package = archive
        .decode_attachment(3, 32 * 1024 * 1024)?
        .ok_or_else(|| other("USA arena241 scene missing"))?;
    let segments = chain::segments(&package, 65536)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .unwrap();
    let tree = ssf::parse(tree_segment, 65536, 65536)?;
    assert_eq!(tree.nodes[0].category(), 3);
    assert_eq!(tree.nodes[0].node_type(), 0);
    assert_eq!(
        tree.nodes[0].name.unwrap().split(|byte| *byte == 0).next(),
        Some(b"Root".as_slice())
    );
    let published = sample_map_pose_with_objects_and_root_at_frame(
        &package,
        None,
        65536,
        Default::default(),
        0.0,
        None,
        &[],
        Some((0, [0.0, 5.0, 0.0])),
    )?
    .unwrap();
    let baseline = pose::evaluate_tree_posed(
        &tree,
        tree_segment.offset,
        translated_root([0.0; 3])?,
        ScaleFlagMode::ForceInherit,
        65536,
        &ScenePose::stored(),
    )?;
    let shifted = pose::evaluate_tree_posed(
        &tree,
        tree_segment.offset,
        translated_root([0.0; 3])?,
        ScaleFlagMode::ForceInherit,
        65536,
        &published.pose,
    )?;
    let mut changed = 0;
    for (before, after) in baseline
        .iter()
        .zip(&shifted)
        .filter_map(|(a, b)| Some((a.as_ref()?, b.as_ref()?)))
    {
        assert!((after.world[1][3] - before.world[1][3] - 5.0).abs() < 0.001);
        changed += 1;
    }
    assert!(
        changed > 1,
        "the original map contains drawable Root descendants"
    );
    assert!(
        !pose::prepare_posed(
            &segments,
            translated_root([0.0; 3])?,
            ScaleFlagMode::ForceInherit,
            lycoris_formats::model::Limits {
                records: 65536,
                vertices: 4 * 1024 * 1024,
                triangles: 4 * 1024 * 1024
            },
            &published.pose
        )?
        .is_empty()
    );
    Ok(())
}
