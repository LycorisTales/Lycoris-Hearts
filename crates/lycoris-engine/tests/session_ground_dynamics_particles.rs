use crate::common;
use common::command;
use common::evd;
use common::header;
use common::selector;

use lycoris_core::{DiskIndex, GameBuild, Tick};
use lycoris_engine::{
    animation_driver::{
        ANIM_KIND_SHIFT, ActorPose, ClipAddress, PoseOutcome, PoseRequest, ResolvedClip,
        TRACK_NAME_BYTES,
    },
    complement::ClipFacts,
    dynamics::{self, Rig, Skeleton},
    movement::{CrossSegment, GroundHit},
    particles::{
        Vector,
        parameters::{
            Acceleration, ColourMode, EmitterParameters, Inherit, Launch, Life, RangeMode, Volume,
        },
    },
    session::{PlaybackSession, TickSnapshot},
    world::{DynamicsRig, EventAssets, LookFacts, ParticlePack},
};
use std::{io, sync::Arc};

fn create(id: u16, variant: u8) -> Vec<u32> {
    command(
        0x20,
        0x01,
        &[selector(id, variant), 0x0000_0001, 0x0001_0101],
    )
}

fn place(id: u16, variant: u8, position: [f32; 3]) -> Vec<u32> {
    command(
        0x30,
        0x01 | (4 << 5),
        &[
            selector(id, variant),
            0,
            position[0].to_bits(),
            position[1].to_bits(),
            position[2].to_bits(),
        ],
    )
}

/// Sixteen bytes as the operand stream carries them, four words little-endian.
fn name_words(name: &[u8]) -> [u32; 4] {
    let mut bytes = [0u8; TRACK_NAME_BYTES];
    for (slot, byte) in bytes.iter_mut().zip(name) {
        *slot = *byte;
    }
    std::array::from_fn(|word| {
        u32::from_le_bytes([
            bytes[word * 4],
            bytes[word * 4 + 1],
            bytes[word * 4 + 2],
            bytes[word * 4 + 3],
        ])
    })
}

const EVENT_SET: u32 = (5 << ANIM_KIND_SHIFT) | 2;
const EVENT_SET_WORD: u32 = 0x0001_0000 | EVENT_SET;

fn create_with_set(id: u16, variant: u8) -> Vec<u32> {
    command(
        0x20,
        0x01,
        &[
            selector(id, variant),
            0x0000_0021,
            0x0001_0101,
            EVENT_SET_WORD,
        ],
    )
}

fn animate(id: u16, variant: u8, slot: u8, index: u32) -> Vec<u32> {
    command(
        0x23,
        0x01,
        &[
            selector(id, variant),
            0,
            (u32::from(slot) + 1) << 24 | index,
        ],
    )
}

fn particle_control(id: u16, variant: u8, node: &[u8], particle: u16) -> Vec<u32> {
    let mut operands = vec![selector(id, variant)];
    operands.extend_from_slice(&name_words(node));
    operands.push(u32::from(particle));
    command(0x38, 0x01 | (1 << 1), &operands)
}

// ---------------------------------------------------------------------------
// A synthetic RLF2 landscape
// ---------------------------------------------------------------------------

/// One kind-0 group, a flat quad at `y = -40` over `0 <= x <= 200`,
/// `0 <= z <= 200`.
///
/// The byte layout is `lycoris_formats::rlf::parse`'s: a sixteen-byte file
/// header, one forty-eight-byte group header carrying the flags, the id, the
/// two counts, the origin and the XZ bounds, then the triangle records
/// (four `u16` indices — the fourth is the auxiliary vertex a kind-0 group
/// interpolates through — and a `u32` payload), the edge records and the
/// vertex array.
fn synthetic_landscape() -> Vec<u8> {
    let vertices: [[f32; 3]; 4] = [
        [0.0, -40.0, 0.0],
        [200.0, -40.0, 0.0],
        [200.0, -40.0, 200.0],
        [0.0, -40.0, 200.0],
    ];
    let triangles: [[u16; 4]; 2] = [[0, 1, 2, 0], [0, 2, 3, 0]];
    let edges: [[u16; 2]; 2] = [[1, 2], [0, 3]];

    let group_bytes = 48 + triangles.len() * 12 + edges.len() * 4;
    let mut out = Vec::new();
    out.extend_from_slice(b"RLF2");
    out.push(1);
    out.push(0);
    out.extend_from_slice(&(vertices.len() as u16).to_le_bytes());
    out.extend_from_slice(&((16 + group_bytes) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    let mut group = vec![0u8; 48];
    group[0..2].copy_from_slice(&0u16.to_le_bytes());
    group[2] = 1;
    group[4..6].copy_from_slice(&(triangles.len() as u16).to_le_bytes());
    group[6..8].copy_from_slice(&(edges.len() as u16).to_le_bytes());
    for (lane, value) in [0.0f32, 0.0, 0.0].into_iter().enumerate() {
        group[8 + lane * 4..12 + lane * 4].copy_from_slice(&value.to_bits().to_le_bytes());
    }
    // Minimum at `+0x18`, maximum at `+0x24`, each an x/y/z triple;
    // `query_group` reads the X and Z lanes of both.
    for (offset, value) in [
        (0x18usize, -1.0f32),
        (0x1c, 0.0),
        (0x20, -1.0),
        (0x24, 201.0),
        (0x28, 0.0),
        (0x2c, 201.0),
    ] {
        group[offset..offset + 4].copy_from_slice(&value.to_bits().to_le_bytes());
    }
    out.extend_from_slice(&group);
    for triangle in triangles {
        for index in triangle {
            out.extend_from_slice(&index.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    for edge in edges {
        for index in edge {
            out.extend_from_slice(&index.to_le_bytes());
        }
    }
    for vertex in vertices {
        for lane in vertex {
            out.extend_from_slice(&lane.to_bits().to_le_bytes());
        }
        out.extend_from_slice(&0f32.to_bits().to_le_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// A synthetic rig
// ---------------------------------------------------------------------------

fn synthetic_rig() -> io::Result<DynamicsRig> {
    let channels = [
        dynamics::NodeChannels {
            position: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            pivot: dynamics::IDENTITY,
            runtime_root: false,
        },
        dynamics::NodeChannels {
            // The chain runs along +X, across gravity. A link parallel to the
            // force is taut: the string link cancels the whole step and the
            // joint never leaves its rest position, which is correct and
            // uninformative.
            position: [10.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            pivot: dynamics::IDENTITY,
            runtime_root: false,
        },
        dynamics::NodeChannels {
            position: [10.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            pivot: dynamics::IDENTITY,
            runtime_root: false,
        },
    ];
    let parents = [None, Some(0u32), Some(1u32)];
    let skeleton = Skeleton::new(&channels, &parents, dynamics::IDENTITY)?;

    let joint = |node: u32, fixed: bool, links: u32, flags: u8| dynamics::tables::JointSpec {
        node,
        constraint: None,
        mass: 1.0,
        radius: 1.0,
        motion_rate: 0.0,
        drag: 0.1,
        rest_rate: 0.0,
        fixed,
        flags,
        link_count: links,
    };
    let spec = dynamics::tables::ManagerSpec {
        node: 1,
        blend: 0.0,
        force: [0.0; 3],
        joints: vec![
            joint(1, true, 1, 0),
            joint(2, false, 0, dynamics::tables::joint_flags::GRAVITY),
        ],
        links: vec![dynamics::tables::LinkSpec {
            source: 0,
            target: 1,
            stiffness: 1.0,
            radius: 1.0,
            trim_start: 0.0,
            trim_end: 0.0,
            kind: 0,
            flags: 0,
            offset: [0.0; 3],
            scale: [1.0; 3],
        }],
        collisions: Vec::new(),
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    };
    let rig = Rig::new(vec![spec], skeleton, None)?;
    let mut node_names = Vec::new();
    for name in [
        b"ROOT".as_slice(),
        b"HAIR00".as_slice(),
        b"HAIR01".as_slice(),
    ] {
        let mut bytes = [0u8; TRACK_NAME_BYTES];
        for (slot, byte) in bytes.iter_mut().zip(name) {
            *slot = *byte;
        }
        node_names.push(bytes);
    }
    Ok(DynamicsRig::new(rig, node_names))
}

// ---------------------------------------------------------------------------
// A synthetic emitter
// ---------------------------------------------------------------------------

/// A point-volume emitter at a fixed rate with no launch, no acceleration and a
/// timed life: the smallest emitter that spawns every tick and dies on a clock,
/// so births and deaths are both exercised.
///
/// `particles.md` §3's per-spawn budget for a point volume is 0 fast draws and
/// 0 Knuth draws, and launch mode 0 draws none either, so this emitter's whole
/// draw cost is the colour block — which makes the published counts a
/// statement about the two generators rather than about the volume.
fn synthetic_emitter() -> EmitterParameters {
    EmitterParameters {
        orbit: Default::default(),
        mesh_normal_push: 0.0,
        partner_node: -1,
        // No inherit chain: the enable bytes clear, no repeat cycle (the
        // 407/2 fireworks wave's fields, inert here as on every fixture map).
        inherit: Inherit::default(),
        repeat_inherit: Inherit::default(),
        repeat_cycle: 0.0,
        repeat_speed_rate: 0.0,
        node: -1,
        pool_size: 16,
        connection: 0,
        renderer: 0,
        // `SSFPARTICLE+0x20`/`+0x24`/`+0x34`: renderer 0 is the dot renderer,
        // so the line width, the stream-vertex spacing and the tail fade are
        // all inert here, as they are on every fixture map.
        width: 0.0,
        extend_line: 0.0,
        tail_alpha_step: 0.0,
        kind: 0,
        // `SSFPARTICLE+0x2E`/`+0x58`: unlit, so no colour rate is ever formed
        // for this synthetic emitter and its published counts are the two
        // generators' alone.
        light_enable: false,
        light_rate: 0.0,
        together: false,
        texture_id: 0,
        life: Life::Age,
        life_param: 0.25,
        follow_node: false,
        layer: 1,
        volume: Volume::Point,
        angle_radius_enabled: false,
        rate: 60.0,
        rate_percent: 100.0,
        extent: [0.0; 4],
        falloff: 0.0,
        launch: Launch::Constant,
        launch_base: [0.0; 4],
        launch_range: [0.0; 4],
        launch_scalars: [0.0; 3],
        acceleration: Acceleration::Constant,
        accel_base: [0.0; 4],
        accel_range: [0.0; 4],
        accel_increase: 0.0,
        colour_mode: ColourMode::Constant,
        colour: [255.0, 255.0, 255.0, 128.0],
        colour_range: [0.0; 4],
        colour_attenuation: Default::default(),
        colour_speed_mode: ColourMode::Constant,
        colour_speed: [0.0; 4],
        colour_speed_range: [0.0; 4],
        colour_accel_mode: lycoris_engine::particles::parameters::ColourAcceleration::Constant,
        colour_accel: [0.0; 4],
        rotation_mode: RangeMode::Constant,
        rotation: [0.0; 2],
        rotation_speed_mode: RangeMode::Constant,
        rotation_speed: [0.0; 2],
        scale_mode: RangeMode::Constant,
        scale: [1.0, 1.0],
        scale_speed_mode: RangeMode::Constant,
        scale_speed: [0.0; 2],
        emitter_life_enabled: false,
        emitter_life: [0.0; 2],
        record: [0, 0, 0],
    }
}

// ---------------------------------------------------------------------------
// The provider
// ---------------------------------------------------------------------------

/// Answers exactly the hooks each case needs. Everything else keeps the trait's
/// `Ok(None)` default, so an unanswered lookup is still a named diagnostic.
#[derive(Default)]
struct TestAssets {
    landscape: Option<Vec<u8>>,
    states: Vec<lycoris_assets::landscape::GroupState>,
    look: Option<LookFacts>,
    rig: bool,
    pack: Option<ParticlePack>,
    map_pack: Option<Arc<lycoris_engine::world::MapParticlePack>>,

    actor_pack: Option<Arc<lycoris_engine::world::MapParticlePack>>,
    /// Every `actor_particle_pack` ask, so a case can pin "one ask per
    /// (actor, disk, selector)".
    actor_pack_asks: usize,
    /// Every `dynamics_rig` ask, so a case can pin "one ask per actor".
    rig_asks: usize,
    /// The value an id-91/92 channel writes into `emitter+0x3EC` on the track
    /// named `EFFECT00`, and the id-93/94 counterpart for `+0x3F0`. `None` is
    /// "the running clip carries no such channel", which is the state every
    /// other case runs in.
    emit_rate: Option<f32>,
    emit_random: Option<f32>,
    /// Whether the provider answers a clip at all, so a case can start an
    /// animation and get a pose.
    clips: bool,
}

impl TestAssets {
    fn with_landscape(mut self) -> io::Result<Self> {
        let bytes = synthetic_landscape();
        let landscape = lycoris_formats::rlf::parse(&bytes, 8, 64)?;
        for group in &landscape.groups {
            self.states
                .push(lycoris_assets::landscape::GroupState::from_authored(group)?);
        }
        drop(landscape);
        self.landscape = Some(bytes);
        Ok(self)
    }
}

impl EventAssets for TestAssets {
    // Synthetic RLF/particle geometry is explicit below; no RBAD/SAF exists.
    common::background::empty_controller_fixture!();
    fn package_facts(
        &mut self,
        _disk: DiskIndex,
    ) -> io::Result<Option<lycoris_engine::world::PackageFacts>> {
        Ok(Some(lycoris_engine::world::PackageFacts {
            present: true,
            attributes: lycoris_engine::actors::AttributeFacts::default(),
        }))
    }

    fn look_facts(&mut self, _disk: DiskIndex) -> io::Result<Option<LookFacts>> {
        Ok(self.look)
    }

    fn has_landscape(&mut self, _map: u32) -> bool {
        self.landscape.is_some()
    }

    fn ground_height(
        &mut self,
        _map: Option<u32>,
        point: [f32; 3],
    ) -> io::Result<Option<GroundHit>> {
        let Some(bytes) = &self.landscape else {
            return Ok(None);
        };
        let landscape = lycoris_formats::rlf::parse(bytes, 8, 64)?;
        let result = lycoris_assets::landscape::query_background(
            Some(&landscape),
            &mut self.states,
            lycoris_assets::landscape::BackgroundQuery {
                point,
                top_parent_y: None,
                enabled: true,
                max_triangles_per_group: 64,
            },
            |_, _| Ok(()),
        )?;
        let Some(selection) = result.cache_update else {
            return Ok(None);
        };
        Ok(Some(GroundHit {
            height: result.height,
            accepted: selection.hit_flags & 1 != 0,
            payload: selection.normal_payload,
            group: (selection.normal_payload >> 24) as u8,
            land_event: selection.event_payload,
            camera_payload: selection.camera_payload,
        }))
    }

    fn ground_cross_line(
        &mut self,
        _map: Option<u32>,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        let Some(bytes) = &self.landscape else {
            return Ok(None);
        };
        let landscape = lycoris_formats::rlf::parse(bytes, 8, 64)?;
        let index = usize::from(group);
        let (Some(record), Some(state)) =
            (landscape.groups.get(index), self.states.get(index).copied())
        else {
            return Ok(None);
        };
        Ok(lycoris_assets::landscape::search_cross_line(
            record,
            landscape.vertices,
            state,
            from,
            to,
            64,
        )?
        .map(|segment| CrossSegment {
            a: segment.a,
            b: segment.b,
            cross: segment.cross,
        }))
    }

    fn dynamics_rig(
        &mut self,
        _actor: lycoris_engine::actors::ActorId,
        _disk: DiskIndex,
    ) -> io::Result<Option<DynamicsRig>> {
        self.rig_asks += 1;
        if !self.rig {
            return Ok(None);
        }
        synthetic_rig().map(Some)
    }

    fn particle_pack(&mut self, _package: DiskIndex) -> io::Result<Option<ParticlePack>> {
        Ok(self.pack.clone())
    }

    fn map_particle_pack(
        &mut self,
        map: u32,
    ) -> io::Result<Option<Arc<lycoris_engine::world::MapParticlePack>>> {
        Ok(self
            .map_pack
            .as_ref()
            .filter(|pack| pack.map == map)
            .cloned())
    }

    fn actor_particle_pack(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::world::MapParticlePack>>> {
        self.actor_pack_asks += 1;
        Ok(self.actor_pack.clone())
    }

    fn actor_node_tree(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::particles::tree::Hierarchy>>> {
        self.actor_pack
            .as_ref()
            .map(|pack| lycoris_engine::particles::tree::hierarchy(&pack.package).map(Arc::new))
            .transpose()
    }

    fn actor_colour_layout(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::animation_colour::ColourModelLayout>>> {
        self.actor_pack
            .as_ref()
            .map(|pack| {
                lycoris_engine::animation_colour::ColourModelLayout::from_package(&pack.package)
                    .map(Arc::new)
            })
            .transpose()
    }

    fn animation_binding_tracks(
        &mut self,
        _address: ClipAddress,
    ) -> io::Result<Option<Vec<lycoris_engine::animation_colour::ColourControllerTrack>>> {
        use lycoris_engine::animation_colour::{ColourControllerTrack, ControllerChannel};
        if !self.clips {
            return Ok(None);
        }
        Ok(Some(
            CLIP_TRACK_NAMES
                .iter()
                .enumerate()
                .map(|(track, source_name)| {
                    let mut name = [0; TRACK_NAME_BYTES];
                    name[..source_name.len()].copy_from_slice(source_name);
                    let mut channels = Vec::new();
                    if track == 1 {
                        for (present, type_id) in [
                            (self.emit_rate.is_some(), 91),
                            (self.emit_random.is_some(), 93),
                        ] {
                            if present {
                                channels.push(ControllerChannel {
                                    type_id,
                                    selector: 0,
                                    axis: 0,
                                    per_object_flag: 0,
                                    parameter_kind: 0,
                                    key_count: 1,
                                    parameter: Vec::new(),
                                });
                            }
                        }
                    }
                    ColourControllerTrack {
                        name,
                        name_hash: source_name.iter().map(|byte| u32::from(*byte)).sum(),
                        lookup_name: !channels.is_empty(),
                        channels,
                    }
                })
                .collect(),
        ))
    }

    fn clip_facts_at(
        &mut self,
        _address: ClipAddress,
        _sample_frame: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        if !self.clips {
            return Ok(None);
        }
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 120.0,
                root_position_type: None,
                root_rotation_type: None,
                root_velocity: [0.0; 3],
                had_controller,
            },
            tracks: CLIP_TRACK_NAMES.len(),
            root_track: None,
            root_rotation_track: None,
            last_key_frame: 120.0,
        }))
    }

    /// The pose the clip publishes: the two node names the synthetic package
    /// carries, with the emitter channels on `EFFECT00`.
    ///
    /// This is the shape `lycoris_session_assets::copy_pose` produces from a
    /// real FAS package — the sampler puts an unmapped float in
    /// `Pose::scalars()` with its type id and the copy routes ids 91/92 to
    /// `TrackPose::emit_rate` and 93/94 to `emit_random`.
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(CLIP_TRACK_NAMES.len())?;
        for (index, name) in CLIP_TRACK_NAMES.iter().enumerate() {
            pose.set_name(index, name);
        }
        if let Some(entries) = request.root_only_entries {
            assert!(entries.is_empty());
            return Ok(Some(PoseOutcome {
                tracks: CLIP_TRACK_NAMES.len(),
                ..PoseOutcome::default()
            }));
        }
        if let Some(row) = pose.row_mut(1) {
            row.emit_rate = self.emit_rate;
            row.emit_random = self.emit_random;
        }
        Ok(Some(PoseOutcome {
            tracks: CLIP_TRACK_NAMES.len(),
            ..PoseOutcome::default()
        }))
    }
}

const CLIP_TRACK_NAMES: [&[u8]; 2] = [b"BONE00", b"EFFECT00"];

// ---------------------------------------------------------------------------
// A synthetic character package with its own effect node
// ---------------------------------------------------------------------------

fn fss_node(
    parent: i32,
    category: u8,
    node_type: u8,
    position: [f32; 3],
    name: &[u8],
) -> [u8; 160] {
    let mut node = [0u8; 160];
    node[0..2].copy_from_slice(&160u16.to_le_bytes());
    node[2..4].copy_from_slice(&0x90u16.to_le_bytes());
    node[4..8].copy_from_slice(&parent.to_le_bytes());
    node[14] = category;
    node[15] = node_type;
    // Local rotation (identity quaternion), position and scale.
    node[0x30..0x34].copy_from_slice(&1f32.to_le_bytes());
    for (lane, value) in position.iter().enumerate() {
        let at = 0x34 + lane * 4;
        node[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    for lane in 0..3 {
        let at = 0x44 + lane * 4;
        node[at..at + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    // Pivot rotation, position and scale.
    node[0x60..0x64].copy_from_slice(&1f32.to_le_bytes());
    for lane in 0..3 {
        let at = 0x74 + lane * 4;
        node[at..at + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    for (slot, byte) in node[0x90..0xA0].iter_mut().zip(name) {
        *slot = *byte;
    }
    node
}

fn synthetic_actor_package() -> Vec<u8> {
    let nodes = [
        fss_node(-1, 0, 6, [0.0, 0.0, 0.0], b"BONE00"),
        fss_node(0, 0, 10, [10.0, 0.0, 0.0], b"EFFECT00"),
    ];
    let length = 32 + nodes.len() * 160 + 4;
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&((length - 16) as u32).to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    // The last segment of the chain: no link to a next one.
    package.extend_from_slice(&0u32.to_le_bytes());
    // Opcode 2: the tree header. Flags bit 0 is what makes the node records
    // carry names at all (`ssf::parse` `tree.flags & 1`).
    package.extend_from_slice(&2u32.to_le_bytes());
    package.extend_from_slice(&1u32.to_le_bytes());
    package.extend_from_slice(&(nodes.len() as u32).to_le_bytes());
    package.extend_from_slice(&3u32.to_le_bytes());
    for node in &nodes {
        package.extend_from_slice(node);
    }
    // Opcode 1 terminates the command stream.
    package.extend_from_slice(&1u32.to_le_bytes());
    assert_eq!(package.len(), length);
    package
}

fn synthetic_actor_pack(
    parameters: EmitterParameters,
) -> Arc<lycoris_engine::world::MapParticlePack> {
    use lycoris_engine::particles::{ParticleTreeEmitter, math};
    let mut authored = math::IDENTITY;
    authored[3][0] = 10.0;
    Arc::new(lycoris_engine::world::MapParticlePack {
        camera_hierarchy: None,
        // An actor package carries its disk index in this slot.
        map: 1572,
        source_address: "disk 1572".to_owned(),
        content_digest: "synthetic-actor-particle-source".to_owned(),
        package: Arc::new(synthetic_actor_package()),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        tree: vec![ParticleTreeEmitter {
            mesh: None,
            light_mask: 0,
            node_index: 1,
            camera_frame_flags: 0,
            multipass: Default::default(),
            parameters,
            sequence: Vec::new(),
            loop_mode: lycoris_formats::fisp::LoopMode::from_byte(0),
            emitter_matrix: authored,
            engine_matrix: math::IDENTITY,
            engine_inverse: math::IDENTITY,
        }],
        materials: vec![None],
        diagnostics: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Session helpers
// ---------------------------------------------------------------------------

use common::prepared_usa as prepared;

fn session_with(
    payload: Vec<u8>,
    assets: TestAssets,
    seeds: (u32, u32),
) -> io::Result<PlaybackSession> {
    let mut options = common::session_options();
    // Existing simulation fixtures explicitly exercise preview continuation.
    options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Preview;
    // D009: independent fast LCG and shared session Knuth are explicit inputs.
    options.policy.particle_fast_seed = seeds.0;
    options.random = lycoris_engine::rng::EngineRandom::from_seed(seeds.1);

    options.policy.hero_loaded_at_entry = false;
    options.checkpoints = lycoris_engine::checkpoint::CheckpointLimits {
        interval: 4,
        ..lycoris_engine::checkpoint::CheckpointLimits::default()
    };
    PlaybackSession::start(prepared(payload), Box::new(assets), options)
}

fn snapshot(session: &PlaybackSession, tick: u64) -> io::Result<TickSnapshot> {
    session
        .history()
        .peek(Tick(tick))
        .cloned()
        .ok_or_else(|| io::Error::other(format!("nothing published at tick {tick}")))
}

fn scene(extra: &[u32]) -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x00, &[300]));
    words.extend(create(1061, 0));

    words.extend(command(0x22, 0x01, &[selector(1061, 0)]));
    words.extend(place(1061, 0, [100.0, 0.0, 100.0]));
    words.extend_from_slice(extra);

    words.extend(command(0x03, 0x00, &[0x0000_0001, 240.0f32.to_bits()]));
    words.extend(command(0x00, 0, &[]));
    evd(&words)
}

/// [`scene`] with an animation-set slot filled and a clip running, so the
/// driver samples a pose every Run and the emitter channels have somewhere to
/// come from.
fn animated_scene() -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x00, &[300]));
    words.extend(create_with_set(1061, 0));
    words.extend(command(0x22, 0x01, &[selector(1061, 0)]));
    words.extend(place(1061, 0, [100.0, 0.0, 100.0]));
    words.extend(animate(1061, 0, 3, 2));
    words.extend(command(0x03, 0x00, &[0x0000_0001, 240.0f32.to_bits()]));
    words.extend(command(0x00, 0, &[]));
    evd(&words)
}

// ---------------------------------------------------------------------------
// 1. Ground
// ---------------------------------------------------------------------------

#[test]
fn command_2f_masks_the_seeded_collision_attribute_and_allows_the_floor_hit() -> io::Result<()> {
    let mut assets = TestAssets {
        look: Some(LookFacts {
            default_rotation_speed: None,
            movement_angle_limit: None,
            interaction_bounds: None,
            attributes: lycoris_engine::head_look::LookAttributes {
                joints: 0,
                weights: [0.0; lycoris_engine::head_look::MAX_JOINTS],
                axis_z: false,
                limits: lycoris_engine::head_look::LookLimits {
                    pitch_min: 0.0,
                    pitch_max: 0.0,
                    yaw: 0.0,
                },
            },
            eye_enabled: false,
            landscape_follow: true,
            collision_attribute: 0x0041_01ff,
            bustup: None,
        }),
        ..TestAssets::default()
    }
    .with_landscape()?;

    let landscape = assets
        .landscape
        .as_mut()
        .ok_or_else(|| io::Error::other("fixture landscape absent"))?;
    for offset in [16 + 48 + 8, 16 + 48 + 12 + 8] {
        landscape[offset..offset + 4].copy_from_slice(&0xc0u32.to_le_bytes());
    }
    let mut extra = Vec::new();
    for (mask, value) in [(0xffff_f1fd, 0), (0xf0, 0xa5), (0x30, 0x10), (0x02, 0)] {
        extra.extend(command(0x2f, 1, &[selector(1061, 0), mask, value]));
    }
    let mut session = session_with(scene(&extra), assets, (0, 0))?;
    let mut attributes = Vec::new();
    let mut saw_scene_mask_floor_hit = false;
    for _ in 0..16 {
        session.advance(1)?;
        if let Some(actor) = session.world().actors.iter().next() {
            if attributes.last() != Some(&actor.floor.attribute) {
                attributes.push(actor.floor.attribute);
            }
            if actor.floor.attribute == 2 {
                assert!(actor.floor_hit);
                assert!((actor.placement.position.y + 40.0).abs() < 0.001);
                saw_scene_mask_floor_hit = true;
            }
        }
    }
    assert_eq!(attributes, [0x0041_01ff, 0x02, 0xa2, 0x92, 0x90]);
    assert!(saw_scene_mask_floor_hit);
    Ok(())
}

#[test]
fn masked_collision_writes_update_only_an_active_override_stash() -> io::Result<()> {
    use lycoris_engine::{
        actors::CreateOutcome,
        commands::{
            DecodedCommand,
            request::{ActorCommand, EngineRequest, RequestOrigin},
        },
        world::{PlaybackPolicy, World},
    };
    for active in [false, true] {
        let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
        let CreateOutcome::Created(id) = world.actors.create(1, 0, None, 0)? else {
            return Err(io::Error::other("fixture actor not created"));
        };
        let actor = world
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("fixture actor missing"))?;
        actor.floor.attribute = 0x0041_01ff;
        actor.collision_override = active;
        actor.collision_stash = 0x1234_56a5;
        for (mask, value) in [(0xffff_f1fd, 0), (0xf0, 0xa5)] {
            world.execute(
                &mut TestAssets::default(),
                EngineRequest::Actor(ActorCommand {
                    origin: RequestOrigin {
                        tick: 0,
                        slot: 0,
                        mode: 1,
                        script: 1,
                    },
                    command: DecodedCommand {
                        offset: 0,
                        header: header(0x2f, 3, 1, false),
                        opcode: 0x2f,
                        argument: 1,
                        operand_count: 3,
                        keep_going: false,
                        operands: vec![selector(1, 0), mask, value],
                    },
                }),
            )?;
        }
        let actor = world
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("fixture actor missing"))?;
        assert_eq!(actor.floor.attribute, 0xa2);
        assert_eq!(
            actor.collision_stash,
            if active { 0x6a0 } else { 0x1234_56a5 }
        );
        assert_eq!(actor.collision_override, active);
    }
    Ok(())
}

#[test]
fn the_floor_follow_regrounds_an_actor_on_the_displayed_maps_landscape() -> io::Result<()> {
    let assets = TestAssets {
        look: Some(LookFacts {
            default_rotation_speed: None,
            movement_angle_limit: None,
            interaction_bounds: None,
            attributes: lycoris_engine::head_look::LookAttributes {
                joints: 0,
                weights: [0.0; lycoris_engine::head_look::MAX_JOINTS],
                axis_z: false,
                limits: lycoris_engine::head_look::LookLimits {
                    pitch_min: 0.0,
                    pitch_max: 0.0,
                    yaw: 0.0,
                },
            },
            eye_enabled: false,
            landscape_follow: true,
            collision_attribute: 0x2,
            bustup: None,
        }),
        ..TestAssets::default()
    }
    .with_landscape()?;
    let mut session = session_with(scene(&[]), assets, (0, 0))?;
    session.advance(8)?;

    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor was created"))?;
    assert!(
        actor.floor.landscape_follow,
        "the RCAD block set [character+0x0A] bit 3, so the follow is armed"
    );
    assert!(actor.floor_hit, "GetCrossVector answered a surface");
    assert!(
        actor.floor_regrounded,
        "the follow is armed, the map owns a landscape and the cast answered, so this actor's Y \
         is the surface's"
    );
    assert!(
        (actor.placement.position.y - (-40.0)).abs() < 0.001,
        "the actor should sit on the quad at y = -40, not at {}",
        actor.placement.position.y
    );
    let stats = session.world().subsystems;
    assert!(stats.ground_casts >= 5, "one cast a Run: {stats:?}");
    assert_eq!(stats.ground_hits, stats.ground_casts);
    assert!(stats.ground_regroundings >= 1, "{stats:?}");
    // The Y lane moves once — the descent onto the quad — and the actor stays
    // grounded afterwards with a zero differ.
    assert!(
        stats.ground_height_changes >= 1 && stats.ground_height_changes < stats.ground_regroundings,
        "a settled actor is still grounded without moving: {stats:?}"
    );
    // The world must **not** report the no-landscape state once a map is
    // displayed and the provider owns one.
    assert!(
        !session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.movement.no_landscape"
                && event.tick.is_some_and(|tick| tick.0 > 2)),
        "the landscape was answered, so the no-landscape note must not stand after the load"
    );
    Ok(())
}

/// A provider that owns no landscape leaves the engine's own behaviour: the
/// cast answers `out = *to` and the character keeps its authored Y.
#[test]
fn a_session_without_a_landscape_regrounds_nobody_and_says_so() -> io::Result<()> {
    let assets = TestAssets {
        look: Some(LookFacts {
            default_rotation_speed: None,
            movement_angle_limit: None,
            interaction_bounds: None,
            attributes: lycoris_engine::head_look::LookAttributes {
                joints: 0,
                weights: [0.0; lycoris_engine::head_look::MAX_JOINTS],
                axis_z: false,
                limits: lycoris_engine::head_look::LookLimits {
                    pitch_min: 0.0,
                    pitch_max: 0.0,
                    yaw: 0.0,
                },
            },
            eye_enabled: false,
            landscape_follow: true,
            collision_attribute: 0x2,
            bustup: None,
        }),
        ..TestAssets::default()
    };
    let mut session = session_with(scene(&[]), assets, (0, 0))?;
    session.advance(8)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor was created"))?;
    assert!(!actor.floor_regrounded);
    assert_eq!(session.world().subsystems.ground_regroundings, 0);
    assert!(
        session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.movement.no_landscape")
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 2. Dynamics
// ---------------------------------------------------------------------------

/// **Engine evidence + host machinery.** One rig integrates inside the Run at
/// the Dynamics stage of `ENGINE_STAGES`, gravity pulls the free joint to `+Y`
/// (`dynamics.md`, "Gravity pulls to **+Y**"), and a checkpoint round trip
/// restores the swing rather than snapping the joint to rest.
#[test]
fn a_dynamics_rig_integrates_inside_a_run_and_survives_a_checkpoint() -> io::Result<()> {
    let assets = TestAssets {
        rig: true,
        ..TestAssets::default()
    };
    let mut session = session_with(scene(&[]), assets, (0, 0))?;
    session.advance(12)?;

    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor was created"))?;
    let rig = actor
        .dynamics
        .as_ref()
        .ok_or_else(|| io::Error::other("the provider's rig did not reach the actor"))?;
    assert_eq!(rig.rig.active_managers(), 1);
    assert_eq!(rig.rig.joints(), 2);
    assert!(
        actor.dynamics_overrides >= 2,
        "both joints are published as node overrides"
    );
    let stats = session.world().subsystems;
    assert_eq!(stats.dynamics_rigs, 1);
    assert!(stats.dynamics_ticks >= 10, "one advance a Run: {stats:?}");
    assert!(stats.dynamics_joints >= 20, "two joints a Run: {stats:?}");

    // The free joint has fallen: `external_force` adds `gvDt.y * dt * dt` on
    // the Y lane only, and `gvDt.y` is +980.
    let free = rig
        .rig
        .joint_position(0, 1)
        .ok_or_else(|| io::Error::other("the free joint has no position"))?;
    let velocity = rig
        .rig
        .joint_velocity(0, 1)
        .ok_or_else(|| io::Error::other("the free joint has no velocity"))?;
    assert!(
        velocity[1] > 0.0,
        "gravity pulls to +Y, so the free joint's Y velocity is positive: {velocity:?}"
    );
    assert!(free[1].is_finite());

    // Host machinery: the checkpoint carries the joint state because the rig
    // lives on the actor and `WorldState` clones the store.
    let checkpoint = session
        .checkpoints()
        .nearest_at_or_before(8)
        .ok_or_else(|| io::Error::other("no checkpoint at or before tick 8"))?;
    let captured = checkpoint
        .world
        .actors
        .iter()
        .next()
        .and_then(|actor| actor.dynamics.as_ref())
        .and_then(|rig| rig.rig.joint_position(0, 1))
        .ok_or_else(|| io::Error::other("the checkpoint carries no joint position"))?;
    assert!(
        captured[1].is_finite(),
        "the checkpoint's joint has a real position"
    );

    // And a seek reproduces the digest uninterrupted play published, which
    // covers the pose the solver wrote.
    let expected = snapshot(&session, 12)?.digest();
    let report = session.seek(Tick(12), |_| false)?;
    assert_eq!(
        snapshot(&session, 12)?.digest(),
        expected,
        "the seek reproduced the swing"
    );
    assert!(report.from.0 <= 12);
    Ok(())
}

/// One ask per actor: a package that answers no rig is asked once and reported
/// once, not once a Run.
#[test]
fn a_package_without_an_ndnc_node_is_asked_once_and_reported_once() -> io::Result<()> {
    let mut session = session_with(scene(&[]), TestAssets::default(), (0, 0))?;
    session.advance(10)?;
    assert_eq!(session.world().subsystems.dynamics_rigs, 0);
    assert_eq!(session.world().subsystems.dynamics_rigs_unresolved, 1);
    assert_eq!(
        session
            .diagnostics()
            .iter()
            .filter(|event| event.code == "session.dynamics.rig_unresolved")
            .count(),
        1
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. Particles
// ---------------------------------------------------------------------------

#[test]
fn strict_particle_guards_require_an_active_consumer() -> io::Result<()> {
    use lycoris_engine::accuracy::UnsupportedBehavior;

    let run = |parameters: EmitterParameters| -> io::Result<Option<UnsupportedBehavior>> {
        let assets = TestAssets {
            actor_pack: Some(synthetic_actor_pack(parameters)),
            ..TestAssets::default()
        };
        let mut options = common::session_options();
        options.policy.hero_loaded_at_entry = false;
        let mut session = PlaybackSession::start(prepared(scene(&[])), Box::new(assets), options)?;
        match session.advance(8) {
            Ok(_) => Ok(None),
            Err(error) => Ok(error
                .get_ref()
                .and_then(|cause| cause.downcast_ref::<UnsupportedBehavior>())
                .cloned()),
        }
    };

    let mut idle = synthetic_emitter();
    idle.rate = 0.0;
    assert_eq!(run(idle)?, None, "an idle untextured engine draws nothing");

    assert_eq!(
        run(synthetic_emitter())?,
        None,
        "native POINT consumer is installed"
    );
    let mut broad = synthetic_emitter();
    broad.renderer = 2;
    assert_eq!(run(broad)?, None, "native broad-line consumer is installed");
    let mut line = synthetic_emitter();
    line.renderer = 1;
    let drawn = run(line)?.expect("live unsupported renderer-1 particle must stop");
    assert_eq!(drawn.finding, "PA01");
    assert!(drawn.form.contains("renderer 1"));

    let mut birth = synthetic_emitter();
    birth.renderer = 3;
    birth.angle_radius_enabled = true;
    assert_eq!(
        run(birth)?,
        None,
        "native angle/radius birth is implemented"
    );

    let mut plane = synthetic_emitter();
    plane.renderer = 3;
    plane.life = Life::Plane;
    assert_eq!(
        run(plane)?,
        None,
        "native plane death consumer is installed"
    );

    let mut random_rate = synthetic_emitter();
    random_rate.renderer = 3;
    random_rate.rate_percent = 50.0;
    assert_eq!(
        run(random_rate)?,
        None,
        "shared Knuth draws are implemented"
    );

    let mut camera = synthetic_emitter();
    camera.renderer = 3;
    camera.rate = 0.0;
    let mut pack = synthetic_actor_pack(camera);
    Arc::get_mut(&mut pack).unwrap().tree[0].camera_frame_flags = 0x4;
    let assets = TestAssets {
        actor_pack: Some(pack),
        ..TestAssets::default()
    };
    let mut options = common::session_options();
    options.policy.hero_loaded_at_entry = false;
    let mut session = PlaybackSession::start(prepared(scene(&[])), Box::new(assets), options)?;
    let error = session
        .advance(8)
        .expect_err("selected camera frame must stop");
    let fault = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<UnsupportedBehavior>())
        .expect("typed PA04 fault");
    assert_eq!(fault.finding, "PA04");
    Ok(())
}

#[test]
fn an_actor_effect_tree_runs_from_its_own_package_and_survives_a_checkpoint() -> io::Result<()> {
    let assets = TestAssets {
        actor_pack: Some(synthetic_actor_pack(synthetic_emitter())),
        ..TestAssets::default()
    };
    let mut session = session_with(scene(&[]), assets, (0x1234_5678, 99))?;
    session.advance(40)?;

    let world = session.world();
    assert_eq!(world.actor_particle_owners.len(), 1);
    assert_eq!(world.actor_particle_owners[0].emitters.len(), 1);
    assert_eq!(world.particles.emitters.len(), 1);
    assert_eq!(world.particles.engines.len(), 1);

    assert_eq!(world.subsystems.particle_requests, 0);
    assert_eq!(world.subsystems.particle_emitters, 1);
    assert!(
        world.subsystems.particle_births > 0,
        "a rate of 60 a second spawns one a Run: {:?}",
        world.subsystems
    );
    assert!(
        world.subsystems.particle_deaths > 0,
        "life mode 1 kills at 0.25 s, which is fifteen Runs"
    );

    let published = snapshot(&session, 40)?;
    assert_eq!(published.particles.emitters, 1);
    assert_eq!(published.sprites.len(), published.particles.live);
    assert!(!published.sprites.is_empty());
    for element in &published.sprites {
        assert!(
            (element.position[0] - 110.0).abs() < 0.001
                && (element.position[2] - 100.0).abs() < 0.001,
            "the emitter rides its node through the actor placement: {:?}",
            element.position
        );
    }

    // The material owner, published in the same shape the map tree uses.
    let actors = &published.particle_actors;
    assert_eq!(actors.len(), 1);
    assert_eq!(actors[0].disk, DiskIndex(1572));
    assert_eq!(actors[0].bindings.len(), 1, "one binding per engine");
    assert_eq!(actors[0].bindings[0].material, 0);
    assert_eq!(
        actors[0].bindings[0].engine, published.sprites[0].engine,
        "the binding addresses the same engine the sprite rows do"
    );
    assert!(published.bytes() >= actors[0].pack.retained_bytes());

    // Host machinery: the tree, the pool and both generator positions are in
    // the checkpoint, so a seek reproduces the same burst rather than building
    // a second tree.
    let expected = published.digest();
    let checkpoint = lycoris_engine::checkpoint::WorldState::capture(session.world());
    assert_eq!(checkpoint.actor_particle_owners.len(), 1);
    let report = session.seek(Tick(40), |_| false)?;
    assert_eq!(
        snapshot(&session, 40)?.digest(),
        expected,
        "the same two seeds replayed the same births"
    );
    assert_eq!(
        session.world().particles.emitters.len(),
        1,
        "seek must not recreate the tree"
    );
    Ok(())
}

#[test]
fn an_id_91_channel_drives_an_actor_emitter_whose_authored_rate_is_zero() -> io::Result<()> {
    let mut parameters = synthetic_emitter();
    parameters.rate = 0.0;
    let silent = TestAssets {
        actor_pack: Some(synthetic_actor_pack(parameters.clone())),
        clips: true,
        ..TestAssets::default()
    };
    let mut session = session_with(animated_scene(), silent, (0x1234_5678, 99))?;
    session.advance(30)?;
    let world = session.world();
    assert_eq!(world.actor_particle_owners.len(), 1);
    assert_eq!(
        world.subsystems.particle_births, 0,
        "the record's own rate is 0 and no channel drives it: {:?}",
        world.subsystems
    );
    assert_eq!(world.subsystems.particle_rate_writes, 0);
    assert_eq!(world.actor_particle_owners[0].drives.len(), 1);
    assert_eq!(
        world.actor_particle_owners[0].drives[0],
        lycoris_engine::world::EmitterDrive::default(),
        "an undriven slot is None, not zero"
    );

    // The same package, the same seeds, with the channel.
    let driven = TestAssets {
        actor_pack: Some(synthetic_actor_pack(parameters)),
        clips: true,
        emit_rate: Some(60.0),
        ..TestAssets::default()
    };
    let mut session = session_with(animated_scene(), driven, (0x1234_5678, 99))?;
    session.advance(30)?;
    let world = session.world();
    assert_eq!(world.particles.emitters.len(), 1);
    assert_eq!(
        world.particles.emit_rate(0),
        Some(60.0),
        "the handler stores the sampled float verbatim into emitter+0x3EC"
    );
    assert_eq!(
        world.actor_particle_owners[0].drives[0].rate,
        Some(60.0),
        "the write is recorded against the tree slot the track's name bound to"
    );
    assert!(
        world.subsystems.particle_rate_writes >= 25,
        "one write per driven emitter per Run: {:?}",
        world.subsystems
    );

    assert_eq!(world.subsystems.particle_requests, 0);
    assert!(
        world.subsystems.particle_births >= 25,
        "60/s at 100% is one birth a Run once the accumulator reaches 1.0: {:?}",
        world.subsystems
    );

    // The births ride the live node, exactly as the undriven tree's frames do:
    // the actor stands at (100, 0, 100) and `EFFECT00` is ten units along +x.
    let published = snapshot(&session, 30)?;
    assert!(!published.sprites.is_empty());
    for element in &published.sprites {
        assert!(
            (element.position[0] - 110.0).abs() < 0.001
                && (element.position[2] - 100.0).abs() < 0.001,
            "{:?}",
            element.position
        );
    }

    // The publication carries the write, and the digest folds it, so a seek
    // that restored a different emitter clock could not report a match.
    assert_eq!(published.particle_actors.len(), 1);
    assert_eq!(
        published.particle_actors[0].drives[0].rate,
        Some(60.0),
        "the snapshot publishes the animated rate beside the bindings"
    );
    let expected_snapshot = published.digest();
    let expected = session.last_digest().to_owned();
    let report = session.seek(Tick(30), |_| false)?;
    assert_eq!(
        report.digest, expected,
        "the rate is recomputed from the replayed pose, and the emitter clock is in the checkpoint"
    );
    assert_eq!(snapshot(&session, 30)?.digest(), expected_snapshot);
    assert_eq!(
        session.world().particles.emitters.len(),
        1,
        "seek must not recreate the tree"
    );
    Ok(())
}

#[test]
fn an_id_93_channel_puts_the_rate_clock_on_its_randomised_branch() -> io::Result<()> {
    let mut parameters = synthetic_emitter();
    parameters.rate = 0.0;
    let assets = TestAssets {
        actor_pack: Some(synthetic_actor_pack(parameters.clone())),
        clips: true,
        emit_rate: Some(60.0),
        emit_random: Some(50.0),
        ..TestAssets::default()
    };
    let mut session = session_with(animated_scene(), assets, (0x1234_5678, 99))?;
    session.advance(30)?;
    let world = session.world();
    assert_eq!(world.actor_particle_owners[0].drives[0].percent, Some(50.0));
    let randomised = world.subsystems.particle_knuth_draws;
    let births = world.subsystems.particle_births;

    let assets = TestAssets {
        actor_pack: Some(synthetic_actor_pack(parameters)),
        clips: true,
        emit_rate: Some(60.0),
        ..TestAssets::default()
    };
    let mut session = session_with(animated_scene(), assets, (0x1234_5678, 99))?;
    session.advance(30)?;
    let plain = session.world().subsystems;
    assert!(
        randomised > plain.particle_knuth_draws,
        "the randomised branch draws Random(10000) once an emitter a tick: {randomised} vs {}",
        plain.particle_knuth_draws
    );
    assert!(
        births < plain.particle_births,
        "the scale is drawn from [percent/100, 1), so it can only slow emission down: {births} vs          {}",
        plain.particle_births
    );
    Ok(())
}

#[test]
fn command_38_emits_into_the_actors_own_emitter_and_creates_none() -> io::Result<()> {
    let mut parameters = synthetic_emitter();
    parameters.rate = 0.0;
    let assets = TestAssets {
        actor_pack: Some(synthetic_actor_pack(parameters)),
        ..TestAssets::default()
    };
    let mut session = session_with(
        scene(&particle_control(1061, 0, b"EFFECT00", 7)),
        assets,
        (0x1234_5678, 99),
    )?;
    session.advance(8)?;
    let world = session.world();
    assert_eq!(world.subsystems.particle_requests, 1);
    assert_eq!(world.subsystems.particle_requests_unrouted, 0);
    assert_eq!(
        world.subsystems.particle_emitters, 1,
        "the tree created the emitter; the command created none"
    );
    assert_eq!(world.particles.emitters.len(), 1);
    assert_eq!(
        world.subsystems.particle_births, 7,
        "the control word's low halfword is Emit's count: {:?}",
        world.subsystems
    );
    // The request is recorded against the emitter it reached, by node name.
    assert_eq!(world.particle_owners.len(), 1);
    assert_eq!(world.particle_owners[0].id, 7);
    assert_eq!(world.particle_owners[0].emitter, 0);
    let published = snapshot(&session, 8)?;
    assert_eq!(published.particle_actors.len(), 1);
    assert_eq!(published.sprites.len(), 7);
    Ok(())
}

#[test]
fn a_particle_request_naming_no_emitter_is_reported_and_creates_none() -> io::Result<()> {
    let mut parameters = synthetic_emitter();
    parameters.rate = 0.0;
    let assets = TestAssets {
        actor_pack: Some(synthetic_actor_pack(parameters)),
        ..TestAssets::default()
    };
    let mut session = session_with(
        scene(&particle_control(1061, 0, b"MISSING", 3)),
        assets,
        (0, 0),
    )?;
    session.advance(6)?;
    assert_eq!(session.world().subsystems.particle_requests, 1);
    assert_eq!(session.world().subsystems.particle_requests_unrouted, 1);
    assert_eq!(session.world().subsystems.particle_births, 0);
    assert!(
        session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.particles.name_unmatched")
    );
    Ok(())
}

#[test]
fn an_actor_tree_is_retired_when_its_package_detaches() -> io::Result<()> {
    let mut session = session_with(
        scene(&[]),
        TestAssets {
            actor_pack: Some(synthetic_actor_pack(synthetic_emitter())),
            ..TestAssets::default()
        },
        (5, 7),
    )?;
    session.advance(10)?;
    assert_eq!(session.world().actor_particle_owners.len(), 1);
    assert_eq!(session.world().particles.emitters.len(), 1);

    let detach = command(0x21, 0x01, &[selector(1061, 0), 2]);
    let mut session = session_with(
        scene(&detach),
        TestAssets {
            actor_pack: Some(synthetic_actor_pack(synthetic_emitter())),
            ..TestAssets::default()
        },
        (5, 7),
    )?;
    session.advance(10)?;
    assert!(
        session.world().actor_particle_owners.is_empty(),
        "the detached package's tree is retired"
    );
    assert!(session.world().particles.emitters.is_empty());
    assert!(
        session
            .history()
            .peek(Tick(10))
            .is_some_and(|snapshot| snapshot.particle_actors.is_empty())
    );
    Ok(())
}

#[test]
fn a_published_sprite_carries_the_unapplied_quad() -> io::Result<()> {
    let mut parameters = synthetic_emitter();
    parameters.scale = [-2.0, 0.0];
    parameters.rotation = [0.5, 0.0];
    let assets = TestAssets {
        actor_pack: Some(synthetic_actor_pack(parameters)),
        ..TestAssets::default()
    };
    let mut session = session_with(scene(&[]), assets, (1, 1))?;
    session.advance(8)?;
    let published = snapshot(&session, 8)?;
    let element = published
        .sprites
        .first()
        .ok_or_else(|| io::Error::other("no element was published"))?;
    assert!(
        (element.quad[0] - 0.5).abs() < f32::EPSILON,
        "the authored theta stands: {:?}",
        element.quad
    );

    assert!(
        (element.quad[1] - -2.0).abs() < f32::EPSILON,
        "the negative X scale survives the publication: {:?}",
        element.quad
    );
    assert!((element.quad[2] - -2.0).abs() < f32::EPSILON);
    let _: Vector = element.position;
    Ok(())
}

#[test]
fn map_particles_publish_once_per_engine_and_replay_from_a_checkpoint() -> io::Result<()> {
    use lycoris_engine::{
        checkpoint::WorldState,
        particles::{ParticleTreeEmitter, math},
        world::MapParticlePack,
    };
    let mut translated = math::IDENTITY;
    translated[3][0] = 10.0;
    let mut inverse = math::IDENTITY;
    inverse[3][0] = -10.0;
    let own = ParticleTreeEmitter {
        mesh: None,
        light_mask: 0,
        node_index: 7,
        camera_frame_flags: 0,
        multipass: Default::default(),
        parameters: synthetic_emitter(),
        sequence: Vec::new(),
        loop_mode: lycoris_formats::fisp::LoopMode::from_byte(0),
        emitter_matrix: translated,
        engine_matrix: translated,
        engine_inverse: inverse,
    };
    let mut together = own.clone();
    together.node_index = 8;
    together.parameters.together = true;
    together.parameters.partner_node = 7;
    let pack = Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 300,
        source_address: "synthetic-map-300".to_owned(),
        content_digest: "synthetic-particle-source".to_owned(),
        package: Arc::new(Vec::new()),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        tree: vec![own, together],
        materials: vec![None, None],
        diagnostics: Vec::new(),
    });
    let assets = TestAssets {
        map_pack: Some(Arc::clone(&pack)),
        ..TestAssets::default()
    };
    let mut session = session_with(scene(&[]), assets, (73, 91))?;
    session.advance(40)?;
    let expected = snapshot(&session, 37)?;
    assert_eq!(expected.particles.emitters, 2);
    assert_eq!(expected.particles.engines, 1);
    assert!(!expected.sprites.is_empty());
    let mut moved_tail = expected.clone();
    moved_tail.sprites[0].previous[0] += 1.0;
    assert_ne!(
        moved_tail.digest(),
        expected.digest(),
        "a BROADLINE tail position changes the picture identity"
    );
    let mut faded_tail = expected.clone();
    faded_tail.sprites[0].previous_colour[3] += 1.0;
    assert_ne!(
        faded_tail.digest(),
        expected.digest(),
        "a BROADLINE historical alpha changes the picture identity"
    );
    let map = expected
        .particle_map
        .as_ref()
        .ok_or_else(|| io::Error::other("map material source was not published"))?;
    assert!(Arc::ptr_eq(&pack, &map.pack));
    assert_eq!(map.bindings.len(), 1, "together owns no draw");
    assert_eq!(map.bindings[0].material, 0);
    assert!(
        expected
            .sprites
            .iter()
            .all(|sprite| (sprite.position[0] - 10.0).abs() < 0.001)
    );
    assert!(expected.bytes() >= pack.retained_bytes());
    let checkpoint = WorldState::capture(session.world());
    assert!(checkpoint.retained_bytes() >= pack.retained_bytes());
    assert_eq!(checkpoint.particle_observed_map, Some(300));
    assert!(checkpoint.map_particle_owner.is_some());
    session.seek(Tick(37), |_| false)?;
    assert_eq!(snapshot(&session, 37)?.digest(), expected.digest());
    let restored = session
        .world()
        .map_particle_owner
        .as_ref()
        .ok_or_else(|| io::Error::other("map owner lost during seek"))?;
    assert!(Arc::ptr_eq(&pack, &restored.pack));
    assert_eq!(
        session.world().particles.emitters.len(),
        2,
        "seek must not recreate the tree"
    );
    Ok(())
}

// Calculate expected cursor/refill draws independently of EngineRandom,
// starting from a deterministic table.
fn shared_rng_fixture() -> ([u32; 56], u32) {
    (
        std::array::from_fn(|i| 0x8000_0021u32.wrapping_add(i as u32 * 7919)),
        50,
    )
}
fn native_draw(state: &mut ([u32; 56], u32)) -> u32 {
    state.1 += 1;
    if state.1 == 56 {
        for i in 1..=55 {
            let other = if i <= 24 { i + 31 } else { i - 24 };
            state.0[i] = state.0[i].wrapping_sub(state.0[other]);
        }
        state.1 = 1;
    }
    state.0[state.1 as usize]
}
fn keep_running(mut words: Vec<u32>) -> Vec<u32> {
    words[0] |= 1 << 31;
    words
}
fn read_random_value(destination: u32) -> Vec<u32> {
    // Command14: assign, destination event value, source event value 0.
    command(0x14, 0, &[0x110, destination, 0])
}
fn shared_rng_session(
    words: Vec<u32>,
    parameters: EmitterParameters,
) -> io::Result<PlaybackSession> {
    let mut options = common::session_options();
    options.policy.hero_loaded_at_entry = false;
    options.policy.particle_fast_seed = 0x1234_5678;
    let (table, cursor) = shared_rng_fixture();
    options.random = lycoris_engine::rng::EngineRandom::from_state(table, cursor)?;
    options.checkpoints.interval = 2;
    PlaybackSession::start(
        prepared(evd(&words)),
        Box::new(TestAssets {
            actor_pack: Some(synthetic_actor_pack(parameters)),
            ..TestAssets::default()
        }),
        options,
    )
}

#[test]
fn shared_knuth_command38_interleaves_script_reads_refusals_and_checkpoint_restore()
-> io::Result<()> {
    for count in [1, 2] {
        let mut parameters = synthetic_emitter();
        parameters.renderer = 3;
        parameters.rate = 0.0;
        parameters.volume = Volume::Box;
        parameters.extent = [2.0, 3.0, 4.0, 0.0];
        parameters.pool_size = 1;
        let mut words = vec![0, 0];
        words.extend(keep_running(create(1, 0)));
        words.extend(command(0x22, 0x01, &[selector(1, 0)])); // tick 1: attach tree, no births
        words.extend(place(1, 0, [0.0; 3])); // tick 2: checkpoint before draws
        words.extend(keep_running(read_random_value(40)));
        words.extend(keep_running(particle_control(1, 0, b"EFFECT00", count)));
        words.extend(keep_running(particle_control(1, 0, b"EFFECT00", 0)));
        words.extend(keep_running(particle_control(1, 0, b"MISSING", 1)));
        words.extend(read_random_value(41)); // all four consumers are in tick 3
        words.extend(command(0x03, 0, &[1, 100.0f32.to_bits()]));
        let mut session = shared_rng_session(words, parameters)?;
        assert!(
            session.world().particles.random().parts().1.is_none(),
            "session owns no second Knuth table"
        );
        session.advance(2)?;
        let mut reference = shared_rng_fixture();
        native_draw(&mut reference); // scene Run 1
        native_draw(&mut reference); // scene Run 2
        assert_eq!(session.interpreter().random.state(), reference);
        let before = reference;
        let scene_value = native_draw(&mut reference) & 0x7fff_ffff;
        let first_stored = native_draw(&mut reference) & 0x7fff_ffff;
        let signs: [f32; 3] = std::array::from_fn(|_| {
            if native_draw(&mut reference) & 1 == 0 {
                1.0
            } else {
                -1.0
            }
        });
        if count == 2 {
            for _ in 0..3 {
                native_draw(&mut reference);
            }
        } // full pool still spends volume draws
        let final_stored = native_draw(&mut reference) & 0x7fff_ffff;
        session.advance(1)?;
        assert_eq!(session.interpreter().values.global[40], scene_value);
        assert_eq!(
            session.interpreter().values.global[41],
            first_stored,
            "value 0 returns its previous store, not the last particle draw"
        );
        assert_eq!(session.interpreter().values.global[0], final_stored);
        assert_eq!(session.interpreter().random.state(), reference);
        assert_eq!(session.world().particles.live_elements(), 1);
        assert_eq!(
            session.world().subsystems.particle_knuth_draws,
            u64::from(count) * 3
        );
        let mut fast = 0x1234_5678u32;
        let expected: [f32; 3] = std::array::from_fn(|axis| {
            fast = fast.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let magnitude = f32::from_bits(0x3f80_0000 | (fast & 0x7f_ffff)) - 1.0;
            magnitude * signs[axis] * [2.0, 3.0, 4.0][axis] + if axis == 0 { 10.0 } else { 0.0 }
        });
        if count == 2 {
            for _ in 0..3 {
                fast = fast.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            }
        }
        assert_eq!(
            session.world().particles.random().parts().0.seed(),
            fast,
            "the actor phase must not rewind Command38 fast draws"
        );
        let position = session.world().particles.engines[0].pool.position[0];
        // Null source resolves the full emitter frame: authored node +10 X.
        for axis in 0..3 {
            assert!(
                (position[axis] - expected[axis]).abs() < 0.00001,
                "axis {axis}: {position:?} vs {expected:?}"
            );
        }
        let digest = snapshot(&session, 3)?.digest();
        session.seek(Tick(2), |_| false)?;
        assert_eq!(session.interpreter().random.state(), before);
        assert_eq!(session.world().particles.live_elements(), 0);
        session.advance(1)?;
        assert_eq!(session.interpreter().random.state(), reference);
        assert_eq!(snapshot(&session, 3)?.digest(), digest);
        assert_eq!(
            session.world().particles.engines[0].pool.position[0],
            position
        );
    }
    Ok(())
}

#[test]
fn shared_knuth_random_rate_runs_off_map_after_scene_and_script_draws() -> io::Result<()> {
    let mut parameters = synthetic_emitter();
    parameters.renderer = 3;
    parameters.rate = 0.0; // randomized clock draws even when no birth is requested
    parameters.rate_percent = 50.0;
    let mut words = vec![0, 0];
    words.extend(keep_running(create(1, 0)));
    words.extend(command(0x22, 0x01, &[selector(1, 0)]));
    for value in 40..48 {
        words.extend(read_random_value(value));
    }
    words.extend(command(0x03, 0, &[1, 100.0f32.to_bits()]));
    let mut session = shared_rng_session(words, parameters)?;
    let mut reference = shared_rng_fixture();
    for tick in 1..=9 {
        let scene = native_draw(&mut reference) & 0x7fff_ffff;
        let stored = if tick > 1 {
            native_draw(&mut reference) & 0x7fff_ffff
        } else {
            scene
        };
        native_draw(&mut reference); // native Random(10000) in rate_clock
        session.advance(1)?;
        assert_eq!(
            session.interpreter().random.state(),
            reference,
            "tick {tick}"
        );
        assert_eq!(session.interpreter().values.global[0], stored);
        if tick > 1 {
            assert_eq!(session.interpreter().values.global[38 + tick], scene);
        }
        assert_eq!(session.world().subsystems.particle_knuth_draws, tick as u64);
        assert_eq!(
            session.world().map.displayed,
            None,
            "off-map actor task remains active"
        );
        assert_eq!(session.world().particles.live_elements(), 0);
    }
    let expected = snapshot(&session, 9)?.digest();
    session.seek(Tick(5), |_| false)?;
    session.advance(4)?;
    assert_eq!(session.interpreter().random.state(), reference);
    assert_eq!(snapshot(&session, 9)?.digest(), expected);
    let mut old = session.export_replay_transcript();
    old.version = 2;
    // Older split-stream recordings cannot be migrated from seed alone.
    let error = session
        .install_replay_transcript(old)
        .expect_err("reject split-stream version 2");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    Ok(())
}

#[test]
fn shared_knuth_strict_failure_rolls_back_scene_script_and_particle_draws() -> io::Result<()> {
    let mut parameters = synthetic_emitter();
    parameters.renderer = 3;
    parameters.rate = 0.0;
    parameters.volume = Volume::Box;
    parameters.extent = [1.0; 4];
    let mut words = vec![0, 0];
    words.extend(keep_running(create(1, 0)));
    words.extend(command(0x22, 1, &[selector(1, 0)]));
    words.extend(keep_running(read_random_value(40)));
    words.extend(keep_running(particle_control(1, 0, b"EFFECT00", 1)));
    // Both native Command68 parameters are authored. The combined AA /
    // CPersistence form reaches its unqualified CPersistence owner after
    // the same script and particle draws; missing RBAD is a native return.
    words.extend(command(0x68, 3, &[0.5f32.to_bits(), 0]));
    let mut session = shared_rng_session(words, parameters)?;
    session.advance(1)?;
    let before = session.interpreter().random.state();
    let values = session.interpreter().values.global;
    let digest = session.last_digest().to_owned();
    let error = session
        .advance(1)
        .expect_err("CPersistence interrupts after the burst");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(session.accuracy_stop().unwrap().finding, "CB10d");
    assert_eq!(session.interpreter().random.state(), before);
    assert_eq!(session.interpreter().values.global, values);
    assert_eq!(session.world().particles.live_elements(), 0);
    assert_eq!(session.world().subsystems.particle_knuth_draws, 0);
    assert!(session.world().particles.random().parts().1.is_none());
    assert_eq!(session.last_digest(), digest);
    assert_eq!(session.tick(), Tick(1));
    Ok(())
}
