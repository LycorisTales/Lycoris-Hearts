use crate::catalog::ModelRow;
use lycoris_assets::motion::{AnimationKind, describe_motion, split_motion};
use lycoris_core::DiskIndex;
use lycoris_engine::actor_session::{ActorFrame, ActorSession};
use lycoris_engine::complement::{
    AnimationRequest, CharacterAnim, ClipFacts, SwitchArm, TickState, behaviour,
};
use lycoris_formats::{
    chain,
    datacenter::DataCenter,
    fas,
    kods::Kods,
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
    ssf,
    vfs::{Address, Vfs},
};
use lycoris_render::{pose::ScenePose, published::PublishedActor};
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Segment/node bound for one entity package, the value `catalog` reads with.
const NODE_LIMIT: usize = 65536;
/// Read bound for one package or one animation member.
const PACKAGE_LIMIT: usize = 16 * 1024 * 1024;
/// Datacenter index bound, the same one the browser loads with.
const DATACENTER_LIMIT: usize = 8 * 1024 * 1024;
/// Clip rows kept for one model. A character owns a few hundred; this only
/// bounds a corrupt index.
const MAX_CLIPS: usize = 4096;

const SYNC_COUNT: f32 = 1.0;

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

// ---------------------------------------------------------------------------
// The clip list
// ---------------------------------------------------------------------------

/// One animation a model owns, addressed and named the way the checker does.
#[derive(Debug, Clone)]
pub struct ClipEntry {
    pub kind: u32,
    /// The set entry: the number the checker's select screen shows as
    /// `basic file` / `sub file` / `event file`.
    pub entry: u32,

    pub member: u32,

    pub index: u32,
    /// `index % stride` for a kind that has variant groups.
    pub motion: Option<u32>,

    pub group: Option<u32>,
    /// Full VFS address, e.g. `1207#1.43/86`.
    pub address: String,
    /// The checker's own label, or a numbered one for a mode with no table.
    pub name: String,

    pub duration: f32,
    pub tracks: usize,
    pub channels: usize,

    pub channels_wrap: bool,
    /// The clip carries a multi-key root channel, so it travels.
    pub travels: bool,

    pub request: Option<(u8, &'static str)>,
}

impl ClipEntry {
    /// The animation kind, when it is one the engine names.
    #[must_use]
    pub fn animation_kind(&self) -> Option<AnimationKind> {
        AnimationKind::from_id(self.kind)
    }
    /// One browser row: the checker's name, then the raw address.
    #[must_use]
    pub fn label(&self) -> String {
        format!("{}   {}", self.name, self.address)
    }
    /// The tab this clip belongs under, which is the checker's own file split.
    #[must_use]
    pub fn file_label(&self) -> &'static str {
        match self.animation_kind() {
            Some(AnimationKind::FieldBasic) => "field basic",
            Some(AnimationKind::FieldSub) => "field sub",
            Some(AnimationKind::BattleBasic) => "battle basic",
            Some(AnimationKind::BattleSub) => "battle sub",
            Some(AnimationKind::Event) => "event",
            None => "other",
        }
    }
}

pub const FIELD_REQUEST_NAMES: [&str; 17] = [
    "stop",
    "idle",
    "idle2",
    "walk",
    "run",
    "trot",
    "kick",
    "baste",
    "talk",
    "stairs up",
    "stairs down",
    "fly idle",
    "fly move",
    "fly kick",
    "fly baste",
    "fly talk",
    "attack move",
];

pub const BATTLE_REQUEST_NAMES: [&str; 7] = [
    "stop",
    "idle",
    "move normal",
    "move fire",
    "move confusion",
    "move curse",
    "idle tired",
];

pub const BATTLE_REQUEST_BASE: u8 = 0x1E;

#[must_use]
pub fn request_for(kind: AnimationKind, motion: u32, group: u32) -> Option<(u8, &'static str)> {
    let (table, names, base): (&[(u8, u8)], &[&'static str], u8) = match kind {
        AnimationKind::FieldBasic => (
            &lycoris_assets::motion::EZ_MOTION_FIELD,
            &FIELD_REQUEST_NAMES,
            0,
        ),
        AnimationKind::BattleBasic => (
            &lycoris_assets::motion::EZ_MOTION_BATTLE[..BATTLE_REQUEST_NAMES.len()],
            &BATTLE_REQUEST_NAMES,
            BATTLE_REQUEST_BASE,
        ),
        _ => return None,
    };
    let motion = u8::try_from(motion).ok()?;
    let group = u8::try_from(group).ok()?;
    let index = table
        .iter()
        .position(|(want_motion, want_group)| *want_motion == motion && *want_group == group)?;
    let name = names.get(index)?;
    Some((base.checked_add(u8::try_from(index).ok()?)?, name))
}

pub fn enumerate_clips(
    source: &dyn AssetSource,
    disk: u32,
    entity: u32,
) -> io::Result<Vec<ClipEntry>> {
    let bytes = source.size(DiskIndex(disk))?;
    let mut centre = DataCenter::load(source, DATACENTER_LIMIT)?;
    let regions = centre.regions(entity, bytes)?;
    let mut vfs = Vfs::new(source, PACKAGE_LIMIT);
    let mut clips: Vec<ClipEntry> = Vec::new();
    for region in &regions {
        if !(1..=6).contains(&region.kind) {
            continue;
        }
        for entry in &region.entries {
            if entry.bytes == 0 {
                continue;
            }
            let set_address = format!("{disk}#{}.{}", region.kind, entry.slot);
            let Ok(address) = set_address.parse::<Address>() else {
                continue;
            };
            let Ok(set) = vfs.read(&address) else {
                continue;
            };
            let Ok(kods) = Kods::parse(&set, 0) else {
                continue;
            };
            let Ok(slices) = kods.internal_slices() else {
                continue;
            };
            for slice in slices {
                if clips.len() >= MAX_CLIPS {
                    return Ok(clips);
                }
                if slice.bytes == 0 || slice.slot != slice.canonical {
                    continue;
                }
                let member_address = format!("{set_address}/{}", slice.slot);
                let Ok(parsed) = member_address.parse::<Address>() else {
                    continue;
                };
                let Ok(member) = vfs.read(&parsed) else {
                    continue;
                };
                let Ok(Some(animation)) = fas::parse(&member, NODE_LIMIT, fas::Limits::default())
                else {
                    continue;
                };
                let member_slot = u32::try_from(slice.slot).unwrap_or(u32::MAX);
                let kind = u32::try_from(region.kind).unwrap_or_default();
                let entry_index = u32::try_from(entry.slot).unwrap_or_default();
                let split =
                    AnimationKind::from_id(kind).and_then(|kind| split_motion(kind, member_slot));
                let name = match AnimationKind::from_id(kind) {
                    Some(kind) => describe_motion(kind, member_slot, Some(entry_index)),
                    None => format!("kind {kind} {entry_index} slot {member_slot}"),
                };
                let (channels_wrap, travels) = clip_behaviour(&animation);
                let request = AnimationKind::from_id(kind)
                    .zip(split)
                    .and_then(|(kind, (motion, group))| request_for(kind, motion, group));
                clips.try_reserve(1).map_err(io::Error::other)?;
                clips.push(ClipEntry {
                    kind,
                    entry: entry_index,
                    member: member_slot,
                    index: member_slot / 2,
                    motion: split.map(|(motion, _)| motion),
                    group: split.map(|(_, group)| group),
                    address: member_address,
                    name,
                    duration: animation.duration,
                    tracks: animation.tracks.len(),
                    channels: animation.channel_count(),
                    channels_wrap,
                    travels,
                    request,
                });
            }
        }
    }
    Ok(clips)
}

fn clip_behaviour(animation: &fas::Animation<'_>) -> (bool, bool) {
    let mut wraps = false;
    let mut travels = false;
    for track in &animation.tracks {
        let root = track.name_bytes() == b"MoveBox";
        for channel in &track.channels {
            if !matches!(channel.out_of_range_after(), fas::OutOfRange::Clamp) {
                wraps = true;
            }
            if root && let fas::Keys::Vector(keys) = &channel.keys {
                let mut first: Option<[f32; 3]> = None;
                for key in keys {
                    match first {
                        None => first = Some(key.value),
                        Some(start) => {
                            if (0..3).any(|axis| {
                                (key.value.get(axis).copied().unwrap_or_default()
                                    - start.get(axis).copied().unwrap_or_default())
                                .abs()
                                    > 1.0e-4
                            }) {
                                travels = true;
                            }
                        }
                    }
                }
            }
        }
    }
    (wraps, travels)
}

// ---------------------------------------------------------------------------
// The camera and the model transform
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewControls {
    pub orbit: crate::geometry_view::Camera,
    /// Clip-space offset, in half-widths of the view volume.
    pub pan: [f32; 2],
}
impl Default for ViewControls {
    fn default() -> Self {
        Self {
            orbit: crate::geometry_view::Camera::default(),
            pan: [0.0; 2],
        }
    }
}
impl ViewControls {
    /// `(clip, view)` for this camera over a scene's own bounds.
    pub fn matrices(
        self,
        center: [f32; 3],
        extent: f32,
    ) -> io::Result<(
        lycoris_assets::skin::MatrixRows,
        lycoris_assets::skin::MatrixRows,
    )> {
        let (mut clip, view) = crate::inspection_camera::matrices(self.orbit, center, extent)?;
        // The projection is orthographic, so a constant added to the clip
        // row's translation slides the view volume sideways without changing
        // its shape — which is what panning an orbit target does.
        clip[0][3] += self.pan[0];
        clip[1][3] += self.pan[1];
        if !clip.iter().flatten().all(|value| value.is_finite()) {
            return Err(other("panned inspection transform overflow"));
        }
        Ok((clip, view))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ModelTransform {
    pub position: [f32; 3],
    /// Degrees, in the engine's own `(pitch, yaw, roll)` order.
    pub rotation: [f32; 3],
}
impl ModelTransform {
    pub fn root(self) -> io::Result<lycoris_assets::transform::NodeMatrices> {
        lycoris_render::published::placement_matrix(lycoris_engine::placement::Placement {
            position: lycoris_engine::placement::Vector3::new(
                self.position[0],
                self.position[1],
                self.position[2],
            ),
            posture: lycoris_engine::placement::Posture {
                pitch: self.rotation[0].to_radians(),
                yaw: self.rotation[1].to_radians(),
                roll: self.rotation[2].to_radians(),
            },
        })
    }
}

// ---------------------------------------------------------------------------
// The transport
// ---------------------------------------------------------------------------

pub struct Transport {
    anim: CharacterAnim,
    /// The clip the counter is running, as an index into the model's clip list.
    pub playing_clip: Option<usize>,
    pub running: bool,

    pub speed: f32,
    pub repeat: bool,

    pub blend: f32,
    /// One-shot single-step request from the transport's Step button.
    pub step: bool,
    /// Laps completed since the clip started, from `TickState::Looped`.
    pub laps: u64,

    pub last_boundary: Option<(f32, f32)>,
}
impl Default for Transport {
    fn default() -> Self {
        Self {
            anim: CharacterAnim::new(),
            playing_clip: None,
            running: true,
            speed: 1.0,
            repeat: true,
            blend: DEFAULT_BLEND_FRAMES,
            step: false,
            laps: 0,
            last_boundary: None,
        }
    }
}

pub const DEFAULT_BLEND_FRAMES: f32 = lycoris_engine::complement::EZ_LASTING_DEFAULT_BLEND;

impl Transport {
    #[must_use]
    pub fn frame(&self) -> f32 {
        self.anim.counter()
    }
    #[must_use]
    pub fn blending(&self) -> bool {
        self.anim.blending()
    }
    #[must_use]
    pub fn end_frame(&self) -> Option<f32> {
        self.anim.end_frame()
    }

    pub fn select(&mut self, clip: usize, facts: ClipFacts, hard_cut: bool) -> io::Result<()> {
        let arm = if self.anim.running().is_some() {
            SwitchArm::ForcedReplace
        } else {
            SwitchArm::NothingRunning
        };
        let request = AnimationRequest {
            index: 1,
            slot: 0,
            behaviour: behaviour::REPLACE,
            repeats: if self.repeat { -1 } else { 0 },
            start_frame: 0.0,
            end_frame: 0.0,
            play_speed: self.speed,
            blend: if hard_cut { 0.0 } else { self.blend },
            context: Default::default(),
        }
        .park_rule();
        self.anim
            .set_animation(request)
            .map_err(|error| other(error.message()))?;
        self.anim.switch(arm, &facts, SYNC_COUNT)?;
        self.playing_clip = Some(clip);
        self.laps = 0;
        self.last_boundary = None;
        Ok(())
    }

    pub fn tick(&mut self) -> TickState {
        let before = self.anim.counter();
        self.anim.set_speed_multiplier(self.speed);
        let state = self.anim.advance(SYNC_COUNT);
        if state == TickState::Looped {
            self.laps += 1;
            self.last_boundary = Some((before, self.anim.counter()));
        }
        state
    }

    pub fn rewind(&mut self, facts: ClipFacts) -> io::Result<()> {
        let Some(clip) = self.playing_clip else {
            return Ok(());
        };
        self.select(clip, facts, true)
    }
    pub fn stop(&mut self) {
        self.anim.stop();
        self.playing_clip = None;
        self.laps = 0;
        self.last_boundary = None;
    }
}

// ---------------------------------------------------------------------------
// The loaded model
// ---------------------------------------------------------------------------

/// One FSS node, for the show/hide list the legacy viewer's node tree offers.
#[derive(Debug, Clone)]
pub struct NodeRow {
    /// FSS tree ordinal inside the package's chain — the first half of
    /// [`crate::scene_pass::ScenePackage::hidden_nodes`].
    pub tree: usize,
    pub index: u32,
    pub name: String,

    pub category: u8,
}

pub struct FaceRig {
    control: lycoris_engine::face::FaceControl,
    random: lycoris_engine::particles::random::FastRandom,
    /// The posed tree's `MorphObject` node.
    node: usize,
    /// Expression records the table carries, for the UI's bound.
    pub expressions: usize,

    pub requested: u8,
    pub bound_channels: usize,
}

impl FaceRig {
    /// Build from the entity's `CharaAttrData` block and its model chain.
    #[must_use]
    pub fn build(attr_block: &[u8], package: &[u8], tree: &ssf::Tree<'_>) -> Option<Self> {
        let node = lycoris_assets::morph::face_bind_node(tree)?;
        let table = lycoris_engine::face::FaceTable::from_chara_attr(attr_block)
            .ok()
            .flatten()?;
        let expressions = table.records.len();
        let morph_ids =
            lycoris_assets::morph::face_morph_ids(package, NODE_LIMIT, NODE_LIMIT, NODE_LIMIT)
                .ok()?;
        let mut control = lycoris_engine::face::FaceControl::default();
        let mut random = lycoris_engine::particles::random::FastRandom::from_seed(1);
        control.init(
            Some(Arc::new(table)),
            &morph_ids,
            lycoris_engine::face::TextureOrderFaces::default(),
            &mut random,
        );
        if !control.bound() {
            return None;
        }
        let bound_channels = control
            .channels()
            .iter()
            .filter(|channel| channel.active())
            .count();
        Some(Self {
            control,
            random,
            node,
            expressions,
            requested: 0,
            bound_channels,
        })
    }

    pub fn tick(&mut self) {
        let mut applied = Vec::new();
        let mut voice = lycoris_engine::face::SilentVoice;
        self.control
            .process(SYNC_COUNT, &mut self.random, &mut voice, &mut applied);
    }
    pub fn request(&mut self, face: u8) {
        self.requested = face;
        self.control.request_face(face);
    }

    pub fn publish(&self, pose: &mut ScenePose) -> io::Result<usize> {
        let mut written = 0;
        for weight in self.control.published() {
            pose.push_morph(lycoris_render::pose::MorphWrite {
                track: usize::MAX,
                channel: usize::from(weight.channel),
                node: self.node,
                target_id: weight.morph_id,
                weight: weight.weight,
            })?;
            written += 1;
        }
        Ok(written)
    }
    #[must_use]
    pub fn current_face(&self) -> u8 {
        self.control.current_face()
    }
}

fn attribute_block(source: &dyn AssetSource, address: &str) -> io::Result<Vec<u8>> {
    let entry = crate::catalog::entry_bytes(source, address, PACKAGE_LIMIT)?;
    let Some(start) = Kods::parse(&entry, 0)?.internal_address(0)? else {
        return Ok(Vec::new());
    };
    let tail = entry
        .get(start..)
        .ok_or_else(|| other("entity entry slot 0 is outside the stored entry"))?;
    Ok(
        lycoris_formats::slz::decode_chain(tail, PACKAGE_LIMIT, 1024)?
            .into_iter()
            .next()
            .unwrap_or_default(),
    )
}

pub struct SessionRig {
    session: ActorSession,
    /// The last Run's publication.
    pub frame: Option<ActorFrame>,

    pub slot: u8,

    installed_set: Option<u32>,
    /// Sentences the session raised once, for the inspector.
    pub notes: Vec<String>,
}

impl SessionRig {
    /// The engine-side session, for a caller that wants a stage's counters.
    #[must_use]
    pub fn session(&self) -> &ActorSession {
        &self.session
    }
}

pub const VIEWER_ANIMATION_SLOT: u8 = 3;

pub const VIEWER_SUB_ANIMATION_SLOT: u8 = 4;

/// What the session's stages did this Run, for the inspector.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionReport {
    pub tick: u64,

    pub dynamics_managers: usize,
    pub dynamics_joints: usize,
    /// Solver outputs produced, and how many reached a track of the clip.
    pub dynamics_overrides: usize,
    pub dynamics_applied: usize,
    /// Published dynamics node matrices the picture installed.
    pub dynamics_matrices: usize,
    /// `[option+0x04]`, `[option+0x20]`/`[+0x24]` and the solved chain length.
    pub head_look_flags: u8,
    pub head_look_current: [f32; 2],
    pub head_look_joints: usize,

    pub gaze: [f32; 2],

    pub face_weights: usize,
    pub face_number: u8,

    pub sub_running: bool,
    pub sub_frame: f32,
    pub sub_tracks: usize,
    pub sub_lanes: usize,
}

pub struct LoadedModel {
    pub address: String,
    pub disk: u32,
    pub entity: u32,

    pub selector: Option<u32>,
    pub bytes: Arc<Vec<u8>>,
    pub nodes: Vec<NodeRow>,
    /// Package offset of the FSS segment the pose is resolved against, and its
    /// ordinal among the chain's FSS segments.
    pub tree_offset: usize,
    pub tree_ordinal: usize,
    pub face: Option<FaceRig>,
}

impl LoadedModel {
    fn parse(
        address: &str,
        disk: u32,
        entity: u32,
        bytes: Arc<Vec<u8>>,
        attr_block: Option<&[u8]>,
    ) -> io::Result<Self> {
        let selector = address
            .split('#')
            .nth(1)
            .and_then(|tail| tail.split('/').next())
            .and_then(|region| region.split('.').nth(1))
            .and_then(|entry| entry.parse::<u32>().ok());
        let mut nodes: Vec<NodeRow> = Vec::new();
        let mut tree_offset = None;
        let mut tree_ordinal = 0usize;
        let mut face = None;
        {
            let segments = chain::segments(&bytes, NODE_LIMIT)?;
            for (ordinal, segment) in segments
                .iter()
                .filter(|segment| segment.magic == *b"FSS\0")
                .enumerate()
            {
                let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
                if tree_offset.is_none() {
                    tree_offset = Some(segment.offset);
                    tree_ordinal = ordinal;
                    if let Some(block) = attr_block {
                        face = FaceRig::build(block, &bytes, &tree);
                    }
                }
                for (index, node) in tree.nodes.iter().enumerate() {
                    nodes.try_reserve(1).map_err(io::Error::other)?;
                    nodes.push(NodeRow {
                        tree: ordinal,
                        index: u32::try_from(index).unwrap_or(u32::MAX),
                        name: node
                            .name
                            .map(|name| {
                                String::from_utf8_lossy(
                                    name.split(|byte| *byte == 0).next().unwrap_or(name),
                                )
                                .into_owned()
                            })
                            .unwrap_or_else(|| format!("node {index}")),
                        category: node.category(),
                    });
                }
            }
        }
        let tree_offset =
            tree_offset.ok_or_else(|| other(format!("{address} carries no FSS tree to pose")))?;
        Ok(Self {
            address: address.to_owned(),
            disk,
            entity,
            selector,
            bytes,
            nodes,
            tree_offset,
            tree_ordinal,
            face,
        })
    }
}

// ---------------------------------------------------------------------------
// The workspace state
// ---------------------------------------------------------------------------

/// What one sampled tick produced, for the transport's readout.
#[derive(Debug, Clone, Copy, Default)]
pub struct LaneReport {
    pub tracks: usize,
    pub unbound_tracks: usize,
    pub refused_channels: usize,

    pub morph_writes: usize,
    /// Face-lane writes inside `morph_writes`.
    pub face_writes: usize,
    /// Texture-controller writes: the material/UV/palette lane.
    pub texture_writes: usize,
    /// Nodes whose UV-shift or UV-modifier lanes the clip moved.
    pub uv_nodes: usize,
}

/// The Models workspace's whole viewer state. Holds no GPU resource.
pub struct ModelViewState {
    /// The source the clip list and the animation members are read through.
    source: Option<(PathBuf, Box<dyn AssetSource>)>,
    pub loaded: Option<LoadedModel>,
    pub clips: Vec<ClipEntry>,
    /// Which datacenter kind the clip list is filtered to; `None` is every one.
    pub kind_filter: Option<u32>,
    pub selected_clip: Option<usize>,
    /// The bytes of the clip the transport is running, kept so the pose can be
    /// sampled without a source read per frame.
    clip_bytes: Option<(usize, Arc<Vec<u8>>)>,
    pub transport: Transport,
    pub pan: [f32; 2],
    pub transform: ModelTransform,
    pub hidden: BTreeSet<(usize, u32)>,
    /// The checker's own static-viewer rule: the drawn node does not receive
    /// the clip's root travel. See the module header.
    pub cancel_root_motion: bool,

    pub face_lane: bool,
    /// The engine's one-actor session, when the source resolved one.
    pub session: Option<SessionRig>,
    /// Whether the Models workspace runs the engine's per-Run pipeline at all.
    ///
    /// Off falls back to the direct `ScenePose::sample_actor` path this
    /// workspace shipped with, which is the clip and the face lane and nothing
    /// else. It exists so the two can be compared in one build, the way
    /// `LYCORIS_ATTACH_FOLD` and `LYCORIS_DYNAMICS_ROOT` let the engine's own
    /// laws be compared — never as a second renderer.
    pub engine_session: bool,

    pub dynamics: bool,

    pub look_target: Option<[f32; 3]>,

    pub look_duration: f32,

    pub sub_clip: Option<usize>,
    pub session_report: SessionReport,
    pub lanes: LaneReport,
    pub notes: Vec<String>,
    pub failure: Option<String>,
    /// Monotonic pose identity handed to [`crate::scene_pass::LivePlacement`],
    /// which compares it instead of walking every track.
    pose_serial: u64,
    /// Wall-clock accumulator for the fixed-step transport.
    last_tick: Option<std::time::Instant>,
    /// Whether the picture must be re-rendered even though nothing is playing.
    dirty: bool,
    /// Whether the uploaded scene must be rebuilt rather than rewritten.
    rebuild: bool,
    /// Hidden nodes as the scene package wants them, rebuilt when the set
    /// changes so the package can borrow a stable slice.
    hidden_list: Vec<(usize, u32)>,
}

impl Default for ModelViewState {
    fn default() -> Self {
        Self {
            source: None,
            loaded: None,
            clips: Vec::new(),
            kind_filter: None,
            selected_clip: None,
            clip_bytes: None,
            transport: Transport::default(),
            pan: [0.0; 2],
            transform: ModelTransform::default(),
            hidden: BTreeSet::new(),
            cancel_root_motion: true,
            face_lane: true,
            session: None,
            engine_session: true,
            dynamics: true,
            look_target: None,

            look_duration: -1.0,
            sub_clip: None,
            session_report: SessionReport::default(),
            lanes: LaneReport::default(),
            notes: Vec::new(),
            failure: None,
            pose_serial: 0,
            last_tick: None,
            dirty: true,
            rebuild: true,
            hidden_list: Vec::new(),
        }
    }
}

/// The engine's own Run rate. One Run is one animation frame
/// (`gfSyncCount == 1`), and the viewer paces the transport to it rather than
/// to the display, so a clip plays at its authored speed on any monitor.
pub const RUN_SECONDS: f64 = 1.0 / 60.0;
/// The most Runs one presented frame may advance, so a stalled window cannot
/// fast-forward a clip by minutes when it comes back.
const MAX_RUNS_PER_FRAME: u32 = 8;

impl ModelViewState {
    /// Mark the picture for a redraw; every control calls this.
    pub fn touch(&mut self) {
        self.dirty = true;
    }
    /// Mark the uploaded scene for a full rebuild (a topology change).
    pub fn touch_topology(&mut self) {
        self.dirty = true;
        self.rebuild = true;
    }
    pub fn clips_of_kind(&self, kind: Option<u32>) -> impl Iterator<Item = (usize, &ClipEntry)> {
        self.clips
            .iter()
            .enumerate()
            .filter(move |(_, clip)| kind.is_none_or(|want| clip.kind == want))
    }
    /// The kinds the loaded model actually owns, in kind order.
    #[must_use]
    pub fn kinds(&self) -> Vec<u32> {
        let mut kinds: Vec<u32> = self.clips.iter().map(|clip| clip.kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }

    pub fn select_clip(&mut self, index: usize, hard_cut: bool) {
        self.failure = None;
        let Some(clip) = self.clips.get(index).cloned() else {
            return;
        };
        let facts = ClipFacts {
            length: clip.duration,
            // A static viewer integrates no root velocity: the drawn node does
            // not receive the clip's travel, so the incoming velocity is zero
            // by construction rather than sampled.
            root_position_type: None,
            root_rotation_type: None,
            root_velocity: [0.0; 3],
            had_controller: self.transport.playing_clip.is_some(),
        };
        if let Err(error) = self.transport.select(index, facts, hard_cut) {
            self.failure = Some(error.to_string());
            return;
        }
        if let Err(error) = self.session_select(&clip, hard_cut) {
            self.failure = Some(error.to_string());
        }
        self.selected_clip = Some(index);
        self.clip_bytes = None;
        self.dirty = true;
    }

    fn session_select(&mut self, clip: &ClipEntry, hard_cut: bool) -> io::Result<()> {
        let repeats = if self.transport.repeat { -1 } else { 0 };
        let speed = self.transport.speed;
        let blend = if hard_cut { 0.0 } else { self.transport.blend };
        let Some(rig) = self.session.as_mut() else {
            return Ok(());
        };
        let set = ActorSession::animation_set(clip.kind, clip.entry);
        let slot = rig.slot;
        if rig.installed_set != Some(set) {
            rig.session.load_animation_set(slot, set)?;
            rig.installed_set = Some(set);
        }
        rig.session.switch_direct(
            slot,
            clip.index,
            behaviour::REPLACE,
            repeats,
            0.0,
            0.0,
            speed,
            blend,
        )
    }
    /// Re-select the running clip from its start with no blend.
    pub fn restart(&mut self) {
        if let Some(index) = self.transport.playing_clip {
            self.select_clip(index, true);
        }
    }
    /// Show or hide one node of one FSS tree.
    pub fn set_hidden(&mut self, tree: usize, node: u32, hidden: bool) {
        let changed = if hidden {
            self.hidden.insert((tree, node))
        } else {
            self.hidden.remove(&(tree, node))
        };
        if changed {
            self.hidden_list = self.hidden.iter().copied().collect();
            self.touch_topology();
        }
    }
    pub fn show_all_nodes(&mut self) {
        if !self.hidden.is_empty() {
            self.hidden.clear();
            self.hidden_list.clear();
            self.touch_topology();
        }
    }
    /// The clip the transport is running, if any.
    #[must_use]
    pub fn running_clip(&self) -> Option<&ClipEntry> {
        self.transport
            .playing_clip
            .and_then(|index| self.clips.get(index))
    }

    /// Attach a source, reusing the open one when the path has not changed.
    fn source_for(&mut self, path: &Path) -> io::Result<&dyn AssetSource> {
        let reopen = self
            .source
            .as_ref()
            .is_none_or(|(current, _)| current != path);
        if reopen {
            let source = open_source(path, DEFAULT_READ_LIMIT)?;
            self.source = Some((path.to_path_buf(), source));
        }
        let (_, source) = self
            .source
            .as_ref()
            .ok_or_else(|| other("model view has no source"))?;
        Ok(source.as_ref())
    }

    /// Replace the shown model, re-reading its clip list.
    fn load(&mut self, path: &Path, row: &ModelRow, bytes: Option<Vec<u8>>) -> io::Result<()> {
        let address = row.address.clone();
        let disk = row.disk;
        let entity = row.entity;
        let source = self.source_for(path)?;
        let bytes = match bytes {
            Some(bytes) => bytes,
            None => crate::catalog::package_bytes(source, &address, PACKAGE_LIMIT)?,
        };

        let attr = attribute_block(source, &address).unwrap_or_default();
        let loaded = LoadedModel::parse(
            &address,
            disk,
            entity,
            Arc::new(bytes),
            (!attr.is_empty()).then_some(attr.as_slice()),
        )?;
        let source = self.source_for(path)?;
        let clips = enumerate_clips(source, disk, entity).unwrap_or_default();
        self.loaded = Some(loaded);
        self.clips = clips;
        self.kind_filter = None;
        self.selected_clip = None;
        self.clip_bytes = None;
        self.transport = Transport::default();
        self.pan = [0.0; 2];
        self.transform = ModelTransform::default();
        self.hidden.clear();
        self.hidden_list.clear();
        self.lanes = LaneReport::default();
        self.failure = None;
        self.pose_serial = 0;
        self.last_tick = None;
        self.session = None;
        self.session_report = SessionReport::default();
        self.look_target = None;
        self.sub_clip = None;
        if self.engine_session {
            match build_session(path, entity, &address, self.dynamics) {
                Ok(rig) => self.session = Some(rig),
                Err(error) => self.notes.push(format!(
                    "the Models workspace fell back to the direct sampler: the engine session could not be started for {address} ({error}). Connect dynamics, eye control and the neck IK need one; the clip and the face lane do not."
                )),
            }
        }
        self.touch_topology();
        Ok(())
    }

    /// Rebuild the session for the loaded model, after `engine session` was
    /// turned back on.
    fn reopen_session(&mut self) {
        let Some((path, model)) = self
            .source
            .as_ref()
            .map(|(path, _)| path.clone())
            .zip(self.loaded.as_ref())
        else {
            return;
        };
        let (entity, address) = (model.entity, model.address.clone());
        match build_session(&path, entity, &address, self.dynamics) {
            Ok(rig) => {
                self.session = Some(rig);
                self.failure = None;

                self.sub_clip = None;
                if let Some(index) = self.transport.playing_clip
                    && let Some(clip) = self.clips.get(index).cloned()
                    && let Err(error) = self.session_select(&clip, true)
                {
                    self.failure = Some(error.to_string());
                }
            }
            Err(error) => self.failure = Some(error.to_string()),
        }
        self.touch();
    }
}

pub fn build_session(
    path: &Path,
    entity: u32,
    address: &str,
    dynamics: bool,
) -> io::Result<SessionRig> {
    let (assets, build, _revision) = crate::playback::SessionSource::open(path)?;
    let mut session = ActorSession::new(build, Box::new(assets));

    let selector = address
        .split('#')
        .nth(1)
        .and_then(|tail| tail.split('/').next())
        .and_then(|region| region.split('.').nth(1))
        .and_then(|entry| entry.parse::<u8>().ok())
        .unwrap_or(0);
    session.install(entity, 0, selector)?;
    session.set_dynamics_enabled(dynamics);
    let notes = session
        .take_diagnostics()
        .into_iter()
        .map(|event| format!("{}: {}", event.code, event.message))
        .collect();
    Ok(SessionRig {
        session,
        frame: None,
        slot: VIEWER_ANIMATION_SLOT,
        installed_set: None,
        notes,
    })
}

// ---------------------------------------------------------------------------
// Sampling one tick
// ---------------------------------------------------------------------------

impl ModelViewState {
    fn pending_runs(&mut self) -> u32 {
        let now = std::time::Instant::now();
        let elapsed = self
            .last_tick
            .map(|last| now.duration_since(last).as_secs_f64())
            .unwrap_or(0.0);
        if std::mem::take(&mut self.transport.step) {
            self.last_tick = Some(now);
            return 1;
        }
        if !self.transport.running || self.transport.playing_clip.is_none() {
            self.last_tick = Some(now);
            return 0;
        }
        let runs = (elapsed / RUN_SECONDS).floor();
        if runs < 1.0 {
            return 0;
        }
        self.last_tick = Some(now);
        if runs > f64::from(MAX_RUNS_PER_FRAME) {
            MAX_RUNS_PER_FRAME
        } else {
            runs as u32
        }
    }

    fn advance(&mut self) -> bool {
        let runs = self.pending_runs();
        if runs == 0 {
            return false;
        }
        if self.session.is_some() {
            self.run_session(runs);
            return true;
        }
        for _ in 0..runs {
            let state = self.transport.tick();
            if state == TickState::Idle {
                break;
            }
            if let Some(face) = self.loaded.as_mut().and_then(|model| model.face.as_mut()) {
                face.tick();
            }
        }
        true
    }

    /// `runs` engine Runs, then this Run's publication and its report.
    fn run_session(&mut self, runs: u32) {
        // The viewer's transform gizmo is the actor's own placement, so the
        // dynamics root (`crate::dynamics::root_matrix`) and the head-look
        // capture read the same world the picture is drawn in.
        let transform = self.transform;
        let Some(rig) = self.session.as_mut() else {
            return;
        };
        rig.session.set_placement(
            transform.position,
            lycoris_engine::placement::Posture {
                pitch: transform.rotation[0].to_radians(),
                yaw: transform.rotation[1].to_radians(),
                roll: transform.rotation[2].to_radians(),
            },
        );
        for _ in 0..runs {
            if let Err(error) = rig.session.run() {
                self.failure = Some(error.to_string());
                return;
            }
        }
        rig.frame = rig.session.frame();
        for event in rig.session.take_diagnostics() {
            let line = format!("{}: {}", event.code, event.message);
            if !rig.notes.contains(&line) && rig.notes.len() < 32 {
                rig.notes.push(line);
            }
        }
        let report = rig.frame.as_ref().map(|frame| SessionReport {
            tick: frame.tick,
            dynamics_managers: frame.dynamics_managers,
            dynamics_joints: frame.dynamics_joints,
            dynamics_overrides: frame.dynamics_overrides,
            dynamics_applied: frame.dynamics_applied,
            dynamics_matrices: frame.pose.as_ref().map_or(0, |pose| pose.dynamics.len()),
            head_look_flags: frame.head_look.flags,
            head_look_current: frame.head_look.current,
            head_look_joints: frame.head_look.joints,
            gaze: frame.head_look.gaze,
            face_weights: frame.face.as_ref().map_or(0, |face| face.weights.len()),
            face_number: frame.face.as_ref().map_or(0, |face| face.face_number),
            sub_running: frame.sub_clip.is_some(),
            sub_frame: frame.sub_frame,
            sub_tracks: frame.sub_overlay.tracks,
            sub_lanes: frame.sub_overlay.lanes,
        });
        if let Some(report) = report {
            self.session_report = report;
        }
    }

    #[must_use]
    pub fn counter(&self) -> f32 {
        self.session
            .as_ref()
            .and_then(|rig| rig.frame.as_ref())
            .map_or_else(|| self.transport.frame(), |frame| frame.counter)
    }

    #[must_use]
    pub fn counter_end(&self) -> Option<f32> {
        match self.session.as_ref().and_then(|rig| rig.frame.as_ref()) {
            Some(frame) => frame.end_frame,
            None => self.transport.end_frame(),
        }
    }

    #[must_use]
    pub fn compensating(&self) -> bool {
        match self.session.as_ref().and_then(|rig| rig.frame.as_ref()) {
            Some(frame) => frame.counter < 0.0,
            None => self.transport.blending() && self.transport.frame() < 0.0,
        }
    }

    /// Move or clear the head-look target point.
    pub fn set_look_target(&mut self, target: Option<[f32; 3]>) {
        self.look_target = target;
        let duration = self.look_duration;
        let Some(rig) = self.session.as_mut() else {
            return;
        };
        let outcome = match target {
            Some(point) => rig.session.look_at(point, duration),
            None => rig.session.clear_look(),
        };
        if let Err(error) = outcome {
            self.failure = Some(error.to_string());
        }
        self.touch();
    }

    pub fn set_sub_clip(&mut self, index: Option<usize>) {
        let entry = index.and_then(|index| self.clips.get(index).cloned());
        let repeats = if self.transport.repeat { -1 } else { 0 };
        let speed = self.transport.speed;
        let Some(rig) = self.session.as_mut() else {
            return;
        };
        let outcome = match entry.as_ref() {
            Some(clip) => {
                let set = ActorSession::animation_set(clip.kind, clip.entry);
                rig.session
                    .load_animation_set(VIEWER_SUB_ANIMATION_SLOT, set)
                    .and_then(|()| {
                        rig.session.sub_animation(
                            VIEWER_SUB_ANIMATION_SLOT,
                            clip.index,
                            behaviour::REPLACE,
                            repeats,
                            0.0,
                            0.0,
                            speed,
                            0.0,
                        )
                    })
            }
            None => rig.session.stop_sub_animation(),
        };
        if let Err(error) = outcome {
            self.failure = Some(error.to_string());
            return;
        }
        self.sub_clip = entry.is_some().then_some(index).flatten();
        self.touch();
    }

    pub fn set_dynamics(&mut self, on: bool) {
        self.dynamics = on;
        if let Some(rig) = self.session.as_mut() {
            rig.session.set_dynamics_enabled(on);
        }
        self.touch();
    }

    pub fn request_face(&mut self, face: u8) {
        if let Some(rig) = self.session.as_mut() {
            let mut request = rig.session.face_request();
            request.face_number = Some(face);
            rig.session.set_face_request(request);
        } else if let Some(control) = self.loaded.as_mut().and_then(|model| model.face.as_mut()) {
            control.request(face);
        }
        self.touch();
    }

    pub fn set_blink_and_mouth(&mut self, blink: Option<u8>, mouth: Option<(u8, u8)>) {
        let Some(rig) = self.session.as_mut() else {
            return;
        };
        let mut request = rig.session.face_request();
        request.blink = blink;
        request.mouth = mouth.map(|(kind, first)| (kind, first, 0xFF));
        rig.session.set_face_request(request);
        self.touch();
    }

    /// Turn the whole engine session on or off.
    pub fn set_engine_session(&mut self, on: bool) {
        if self.engine_session == on {
            return;
        }
        self.engine_session = on;
        if on {
            self.reopen_session();
        } else {
            self.session = None;
            self.session_report = SessionReport::default();
            self.touch();
        }
    }

    /// The animation package of the running clip, read once and retained.
    fn running_clip_bytes(&mut self) -> io::Result<Option<Arc<Vec<u8>>>> {
        let Some(index) = self.transport.playing_clip else {
            return Ok(None);
        };
        if let Some((cached, bytes)) = &self.clip_bytes
            && *cached == index
        {
            return Ok(Some(bytes.clone()));
        }
        let Some(clip) = self.clips.get(index).cloned() else {
            return Ok(None);
        };
        let Some((path, _)) = &self.source else {
            return Ok(None);
        };
        let path = path.clone();
        let source = self.source_for(&path)?;
        let bytes = Arc::new(crate::catalog::package_bytes(
            source,
            &clip.address,
            PACKAGE_LIMIT,
        )?);
        self.clip_bytes = Some((index, bytes.clone()));
        Ok(Some(bytes))
    }

    fn sample_pose(&mut self) -> io::Result<ScenePose> {
        if self.session.is_some() {
            return self.published_pose();
        }
        let Some(bytes) = self.running_clip_bytes()? else {
            self.lanes = LaneReport::default();
            return Ok(ScenePose::stored());
        };
        let Some(model) = self.loaded.as_ref() else {
            return Ok(ScenePose::stored());
        };
        let package = model.bytes.clone();
        let tree_offset = model.tree_offset;
        let cancel = self.cancel_root_motion;

        let frame = self.transport.frame().max(0.0);
        let segments = chain::segments(&package, NODE_LIMIT)?;
        let segment = segments
            .iter()
            .find(|segment| segment.offset == tree_offset)
            .ok_or_else(|| other("the posed FSS segment is no longer in the package"))?;
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        let animation = fas::parse(&bytes, NODE_LIMIT, fas::Limits::default())?
            .ok_or_else(|| other("the selected clip carries no HFAS header"))?;
        let mut pose = if cancel {
            ScenePose::sample_actor(&tree, tree_offset, &animation, frame, false)?
        } else {
            ScenePose::sample(&tree, tree_offset, &animation, frame, false)?
        };
        let clip_morphs = pose.morph_writes().len();
        let mut face_writes = 0;
        if self.face_lane
            && let Some(face) = model.face.as_ref()
        {
            face_writes = face.publish(&mut pose)?;
        }
        let uv_nodes = (0..pose.node_count())
            .filter(|index| {
                let node = pose.node(*index);
                node.uv_modifier.iter().any(Option::is_some)
                    || node.texture_shift.iter().any(Option::is_some)
            })
            .count();
        self.lanes = LaneReport {
            tracks: pose.bindings().len(),
            unbound_tracks: pose.unbound_tracks(),
            refused_channels: pose.refusals(),
            morph_writes: clip_morphs + face_writes,
            face_writes,
            texture_writes: pose.texture_writes().len(),
            uv_nodes,
        };
        Ok(pose)
    }

    fn published_pose(&mut self) -> io::Result<ScenePose> {
        let Some(model) = self.loaded.as_ref() else {
            return Ok(ScenePose::stored());
        };
        let Some(frame) = self.session.as_ref().and_then(|rig| rig.frame.as_ref()) else {
            self.lanes = LaneReport::default();
            return Ok(ScenePose::stored());
        };
        let Some(published) = frame.pose.as_ref() else {
            // The option still writes the bound polygon when no SAF track ran.
            self.lanes = LaneReport::default();
            let mut stored = ScenePose::stored();
            if let Some(output) = frame.eye_uv.as_ref() {
                let segments = chain::segments(&model.bytes, NODE_LIMIT)?;
                let segment = segments
                    .iter()
                    .find(|segment| segment.offset == model.tree_offset)
                    .ok_or_else(|| other("the eye's FSS segment vanished"))?;
                let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
                lycoris_render::published::apply_eye_uv(
                    &mut stored,
                    &tree,
                    model.tree_offset,
                    output,
                )?;
            }
            return Ok(stored);
        };
        let package = model.bytes.clone();
        let tree_offset = model.tree_offset;
        let segments = chain::segments(&package, NODE_LIMIT)?;
        let segment = segments
            .iter()
            .find(|segment| segment.offset == tree_offset)
            .ok_or_else(|| other("the posed FSS segment is no longer in the package"))?;
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        let actor = PublishedActor {
            pose: published,
            head_look: Some(&frame.head_look),
            eye_uv: frame.eye_uv.as_ref(),
            face: self.face_lane.then_some(frame.face.as_ref()).flatten(),
        };
        let (pose, stats) = ScenePose::from_published(&tree, tree_offset, &actor)?;
        let uv_nodes = (0..pose.node_count())
            .filter(|index| {
                let node = pose.node(*index);
                node.uv_modifier.iter().any(Option::is_some)
                    || node.texture_shift.iter().any(Option::is_some)
            })
            .count();
        self.lanes = LaneReport {
            tracks: stats.bound,
            unbound_tracks: stats.unbound,
            refused_channels: stats.refusals,
            morph_writes: pose.morph_writes().len(),
            face_writes: stats.morph_weights,
            texture_writes: pose.texture_writes().len(),
            uv_nodes,
        };
        Ok(pose)
    }
}

// ---------------------------------------------------------------------------
// The GPU side
// ---------------------------------------------------------------------------

/// Bring the Models workspace's picture to this frame.
///
/// Returns `true` when this module owned the frame, which is what lets
/// [`crate::viewport::sync`] keep its stored-pose path for every other case.
pub fn sync(
    geometry: &mut Option<crate::geometry_view::GeometryView>,
    shell: &mut crate::shell::Shell,
    render: &egui_wgpu::RenderState,
) -> bool {
    let Some((path, row)) = shell.model_context() else {
        return false;
    };
    // A package the browser just read is handed over rather than read again.
    if let Some(request) = shell.take_scene_request() {
        let fresh = request.address == row.address
            && shell
                .model_view
                .loaded
                .as_ref()
                .is_none_or(|model| model.address != request.address);
        if fresh && let Err(error) = shell.model_view.load(&path, &row, Some(request.bytes)) {
            shell.model_view.failure = Some(error.to_string());
            shell.report_failure(format!("{}: {error}", row.address));
            shell.model_view.loaded = None;
            return true;
        }
    }
    if shell.model_view.loaded.is_none() {
        return false;
    }
    let moved = shell.model_view.advance();
    let camera_dirty = shell.take_camera_dirty();
    if !(moved || camera_dirty || shell.model_view.dirty || geometry.is_none()) {
        return true;
    }
    shell.model_view.dirty = false;
    if moved {
        shell.model_view.pose_serial = shell.model_view.pose_serial.wrapping_add(1);
    }
    let pose = match shell.model_view.sample_pose() {
        Ok(pose) => pose,
        Err(error) => {
            shell.model_view.failure = Some(error.to_string());
            return true;
        }
    };
    let root = match shell.model_view.transform.root() {
        Ok(root) => root,
        Err(error) => {
            shell.model_view.failure = Some(error.to_string());
            return true;
        }
    };
    if let Err(error) = upload(geometry, shell, render, &pose, root) {
        shell.model_view.failure = Some(error.to_string());
        shell.report_failure(format!("model view: {error}"));
    }
    true
}

fn upload(
    geometry: &mut Option<crate::geometry_view::GeometryView>,
    shell: &mut crate::shell::Shell,
    render: &egui_wgpu::RenderState,
    pose: &ScenePose,
    root: lycoris_assets::transform::NodeMatrices,
) -> io::Result<()> {
    let state = &shell.model_view;
    let Some(model) = state.loaded.as_ref() else {
        return Ok(());
    };
    let packages = [crate::scene_pass::ScenePackage {
        model_camera_binding: None,
        renderer_constructor_flags_59d: None,
        filter_capture_mode: None,
        prepared_materials: None,
        label: model.address.clone(),
        bytes: &model.bytes,
        // The whole placement is the live root below, so the package's own
        // translation stays zero — the rule `live_actors::PreparedActors`
        // states for a character drawn from its object matrix.
        position: [0.0; 3],
        model_index: 0,
        receiver: false,
        focus: true,
        hidden_nodes: &state.hidden_list,
        palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
        node_palette_morphs: &[],
        texture_modifiers: &[],
        static_texture_comparison: false,
        colour_rate: [1.0; 4],
        // Not a bust-up clone: this path draws no portrait.
        bustup: None,
    }];
    let live = [Some(crate::scene_pass::LivePlacement {
        root,
        pose,
        page: state.pose_serial,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    })];
    let rebuild = state.rebuild || geometry.is_none();
    let texture_filter = shell.cutscenes.settings.texture_filter;
    let options = crate::scene_pass::SceneOptions {
        texture_filter,
        ..crate::scene_pass::SceneOptions::default()
    };
    if !rebuild
        && let Some(view) = geometry.as_mut()
        && view
            .rewrite_scene_content(&render.device, &render.queue, &packages, &live, None, None)
            .is_ok()
    {
        return present(geometry, shell, render);
    }
    let view = crate::geometry_view::GeometryView::new_with_live_scene_owned(
        &crate::scene_pass::ordered_alpha_admission::for_render(render),
        &packages,
        &live,
        crate::geometry_view::CaptureTarget::default(),
        options,
        None,
    )?;
    let label = format!(
        "{} · {} triangles · {} decoded textures · {} unresolved",
        model.address, view.triangles, view.decoded_assets, view.unresolved_assets
    );
    let facts = view.scene_facts(
        crate::effects_report::SceneKind::Model,
        model.address.clone(),
    );
    let id = {
        let texture = view.texture.create_view(&Default::default());
        let mut renderer = render.renderer.write();
        if let Some((previous, _)) = shell.preview.take() {
            renderer.free_texture(&previous);
        }
        renderer.register_native_texture(
            &render.device,
            &texture,
            egui_wgpu::wgpu::FilterMode::Linear,
        )
    };
    *geometry = Some(view);
    shell.preview = Some((id, label));
    shell.set_scene(Some(facts));
    shell.model_view.rebuild = false;
    present(geometry, shell, render)
}

/// Draw the uploaded scene through the orbit, with the viewer's pan applied.
fn present(
    geometry: &mut Option<crate::geometry_view::GeometryView>,
    shell: &mut crate::shell::Shell,
    render: &egui_wgpu::RenderState,
) -> io::Result<()> {
    let Some(view) = geometry.as_ref() else {
        return Ok(());
    };
    let controls = ViewControls {
        orbit: shell.camera,
        pan: shell.model_view.pan,
    };
    let (clip, camera_view) = controls.matrices(view.scene().center(), view.scene().extent())?;
    view.render_frame(
        &render.device,
        &render.queue,
        &crate::geometry_view::FrameRequest {
            projected: &[],
            clip,
            view: camera_view,
            viewport: None,
            background: crate::geometry_view::INSPECTION_BACKGROUND,
            shadows: &[],
            camera: None,
            focus: None,
            shadow_clip: None,
        },
    )
}

// ---------------------------------------------------------------------------
// The user interface
// ---------------------------------------------------------------------------

/// Pixels of drag per clip-space unit of pan. The view volume is two units
/// wide, so one full drag across the picture pans one whole volume.
const PAN_PER_PIXEL: f32 = 1.0 / 640.0;

pub fn central(
    state: &mut ModelViewState,
    camera: &mut crate::geometry_view::Camera,
    ui: &mut egui::Ui,
    preview: Option<(egui::TextureId, &str)>,
) -> bool {
    let Some((id, label)) = preview else {
        ui.add_space(28.0);
        ui.heading("No model selected");
        ui.label(
            "Choose a source in the header, then a package in the browser. \
             Nothing is displayed until real data has been decoded.",
        );
        return false;
    };
    let before = (*camera, state.pan);
    ui.label(label);
    let target = crate::geometry_view::CaptureTarget::default();
    let aspect = target.width as f32 / target.height as f32;
    let available = ui.available_size();
    let width = available.x.min(available.y * aspect).max(1.0);
    let size = egui::vec2(width, width / aspect);
    let response = ui.add(egui::Image::new((id, size)).sense(egui::Sense::click_and_drag()));
    if response.dragged() {
        let delta = response.drag_delta();
        if ui.input(|input| input.modifiers.shift) {
            state.pan[0] += delta.x * PAN_PER_PIXEL;
            // Clip space is y-up and the drag is y-down.
            state.pan[1] -= delta.y * PAN_PER_PIXEL;
        } else {
            camera.yaw = (camera.yaw - delta.x * 0.4).clamp(-180.0, 180.0);
            camera.pitch = (camera.pitch + delta.y * 0.4).clamp(-89.0, 89.0);
        }
    }
    if response.hovered() {
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if scroll != 0.0 {
            camera.zoom = (camera.zoom * (1.0 + scroll * 0.002)).clamp(0.1, 8.0);
        }
    }
    if response.double_clicked() {
        *camera = crate::geometry_view::Camera::default();
        state.pan = [0.0; 2];
    }
    ui.small(
        "Drag: orbit · shift-drag: pan · wheel: zoom · double-click: reset view. The orbit and the zoom are the shared inspection transform; the pan is a clip-space target offset, the checker's own debug motion checker+0x200.",
    );
    let changed = before != (*camera, state.pan);
    if changed {
        state.dirty = true;
    }
    changed
}

/// The transport bar, directly below the viewing area.
pub fn transport(state: &mut ModelViewState, ui: &mut egui::Ui) {
    if state.loaded.is_none() {
        ui.weak("No model loaded · select a package in the browser.");
        return;
    }
    let running = state.running_clip().cloned();
    ui.horizontal_wrapped(|ui| {
        let playing = state.transport.running;
        if ui
            .button(if playing { "Pause" } else { "Play" })
            .on_hover_text("debug motion checker+0x1FC, toggled")
            .clicked()
        {
            state.transport.running = !playing;
            state.last_tick = None;
            state.touch();
        }
        if ui
            .button("Step")
            .on_hover_text(
                "One Run. The checker's frame step is pause value 2, turned back into 1 by the next control motion.",
            )
            .clicked()
        {
            state.transport.running = false;
            state.transport.step = true;
            state.touch();
        }
        if ui.button("Restart").clicked() {
            state.restart();
        }
        if ui.button("Stop").clicked() {
            state.transport.stop();
            state.selected_clip = None;
            state.touch();
        }
        let mut repeat = state.transport.repeat;
        if ui
            .checkbox(&mut repeat, "Loop")
            .on_hover_text(
                "CHR_ANIMDAT+0x08, the repeat count copied to character anim+0xC8: -1 loops for ever, 0 plays once. Takes effect on the next clip change.",
            )
            .changed()
        {
            state.transport.repeat = repeat;
            state.restart();
        }
        ui.separator();
        let mut speed = state.transport.speed;
        if ui
            .add(
                egui::Slider::new(&mut speed, 0.01..=4.0)
                    .text("speed")
                    .clamping(egui::SliderClamping::Always),
            )
            .on_hover_text(
                "debug motion checker+0x1F8, the play speed pushed every frame through set playing animation speed. The checker's own range is [0.01, 99.99].",
            )
            .changed()
        {
            state.transport.speed = speed;
            state.touch();
        }
    });
    ui.horizontal_wrapped(|ui| {
        match &running {
            Some(clip) => {
                let end = state.counter_end().unwrap_or(clip.duration);
                ui.monospace(format!("frame : {:8.3}  /  {end:8.3}", state.counter()));
                if state.compensating() {
                    ui.colored_label(
                        egui::Color32::from_rgb(225, 190, 110),
                        "( compensating )",
                    )
                    .on_hover_text(
                        "The blend: change animation sub stores set auto complement's negative return into the frame counter. The complement points are runtime state no file carries, so the incoming clip is sampled at its own first frame while the counter climbs to zero.",
                    );
                }
                ui.label(format!("laps {}", state.transport.laps));
                if let Some((before, after)) = state.transport.last_boundary {
                    ui.small(format!("last wrap {before:.3} -> {after:.3}"));
                }
            }
            None => {
                ui.monospace("frame :      ---  /      ---");
                ui.weak("stop");
            }
        }
        ui.separator();
        let mut cancel = state.cancel_root_motion;
        if state.session.is_some() {
            ui.weak("root travel: retargeted by the session (0x002A3374)");
        } else if ui
            .checkbox(&mut cancel, "cancel root motion")
            .on_hover_text(
                "On: ScenePose::sample_actor, change animation sub's MoveBox retarget onto the motion proxy — a drawn character never receives the clip's travel. Off: the ordinary global apply, so the clip walks the model as debug motion checker lets it (its navigator gizmo +0x270 draws the root point instead).",
            )
            .changed()
        {
            state.cancel_root_motion = cancel;
            state.touch();
        }
        let mut face = state.face_lane;
        if ui
            .checkbox(&mut face, "face lane")
            .on_hover_text(
                "face morph total control process, driven from the engine and published as set morph value writes.",
            )
            .changed()
        {
            state.face_lane = face;
            state.touch();
        }
    });
    session_controls(state, ui);
    if let Some(failure) = &state.failure {
        ui.colored_label(egui::Color32::from_rgb(220, 140, 120), failure);
    }
}

/// The session row: the pipeline switch, connect dynamics and the look target.
///
/// These three are the whole of what a headless one-actor session adds over the
/// direct sampler, so they sit together and each says which engine object it
/// is.
pub fn session_controls(state: &mut ModelViewState, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        let mut engine = state.engine_session;
        if ui
            .checkbox(&mut engine, "engine session")
            .on_hover_text(
                "On: one actor in a real World, stepped through character manager run — the animation and sub-animation lanes, face morph total control, eye control process, inverse kinematics, chara make matrix manager's fold and connect dynamics manager run — and the picture built from that Run's published pose, exactly as a cutscene's is. Off: the direct ScenePose::sample_actor sampler, which is the clip and the face lane alone.",
            )
            .changed()
        {
            state.set_engine_session(engine);
        }
        let running = state.session.is_some();
        ui.add_enabled_ui(running, |ui| {
            let mut dynamics = state.dynamics;
            if ui
                .checkbox(&mut dynamics, "dynamics")
                .on_hover_text(
                    "connect dynamics manager run: the hair and cloth solver, run after the differ has published the world placement and after the head-look's pre-fold local writes reach the skeleton (0x50007000 before 0x80000000). Off drops the rig, which is the state a package with no type-0x17 node leaves the stage in — every node then keeps whatever the animation produced.",
                )
                .changed()
            {
                state.set_dynamics(dynamics);
            }
            let mut look = state.look_target.is_some();
            if ui
                .checkbox(&mut look, "look at")
                .on_hover_text(
                    "opcode 0x2d mode 0, set target vector. The RCAD record's joint count and weights turn LOOK's ancestors (inverse kinematics) and those turned quaternions are in the dynamics anchors before the solver's first instruction.",
                )
                .changed()
            {
                state.set_look_target(
                    look.then_some(state.look_target.unwrap_or([0.0, 40.0, 200.0])),
                );
            }
            if let Some(mut target) = state.look_target {
                let mut moved = false;
                for (axis, name) in ["x", "y", "z"].iter().enumerate() {
                    if let Some(value) = target.get_mut(axis) {
                        moved |= ui
                            .add(
                                egui::DragValue::new(value)
                                    .speed(2.0)
                                    .prefix(format!("{name} : ")),
                            )
                            .changed();
                    }
                }
                if moved {
                    state.set_look_target(Some(target));
                }
            }
            let selected = state.selected_clip;
            let mut sub = state.sub_clip.is_some();
            ui.add_enabled_ui(sub || selected.is_some(), |ui| {
                if ui
                    .checkbox(&mut sub, "sub motion")
                    .on_hover_text(
                        "set sub animation, the second animation controller at [anim+0x304]. It runs the clip selected in the list as an overlay on the main one: its tracks replace the main clip's lane by lane, and the MoveBox proxy row refuses whole-position and whole-rotation channels. Off is opcode 0x25's sub arm, stop sub animation, which leaves the main controller alone.",
                    )
                    .changed()
                {
                    state.set_sub_clip(if sub { selected } else { None });
                }
            });
        });
    });
    if state.session.is_some() {
        let report = state.session_report;
        let sub = if report.sub_running {
            format!(
                " · sub motion frame {:.1}, {} tracks / {} lanes overlaid",
                report.sub_frame, report.sub_tracks, report.sub_lanes,
            )
        } else {
            String::new()
        };
        ui.small(format!(
            "run {} · dynamics {} managers / {} joints, {} outputs, {} on tracks, {} matrices \
             published · head-look flags {:#04x} current ({:.2}, {:.2}) over {} joints · gaze \
             ({:.2}, {:.2}) · face {} weights, expression {}{sub}",
            report.tick,
            report.dynamics_managers,
            report.dynamics_joints,
            report.dynamics_overrides,
            report.dynamics_applied,
            report.dynamics_matrices,
            report.head_look_flags,
            report.head_look_current[0],
            report.head_look_current[1],
            report.head_look_joints,
            report.gaze[0],
            report.gaze[1],
            report.face_weights,
            report.face_number,
        ));
    }
}

/// The clip list, the model transform, the node list and the lane report.
pub fn inspector(state: &mut ModelViewState, ui: &mut egui::Ui) {
    let Some(model) = state.loaded.as_ref() else {
        ui.weak("No model loaded.");
        return;
    };
    let address = model.address.clone();
    let selector = model.selector;
    let node_rows = model.nodes.clone();
    let face = model.face.as_ref().map(|face| {
        (
            face.expressions,
            face.bound_channels,
            face.requested,
            face.current_face(),
        )
    });
    ui.collapsing("Animations", |ui| {
        ui.small(format!(
            "{} clips · model {address}{}",
            state.clips.len(),
            selector.map_or(String::new(), |value| format!(" · selector {value}"))
        ));
        ui.small(
            "Datacenter kinds 1..6 of the entity's own archive. The set id a character anim slot holds is (kind << 10) | entry; pcc load ORs it.",
        );
        let kinds = state.kinds();
        let mut filter = state.kind_filter;
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(filter.is_none(), "all").clicked() {
                filter = None;
            }
            for kind in kinds {
                let label = AnimationKind::from_id(kind)
                    .map(AnimationKind::label)
                    .unwrap_or("other");
                if ui
                    .selectable_label(filter == Some(kind), format!("{label} ({kind})"))
                    .clicked()
                {
                    filter = Some(kind);
                }
            }
        });
        if filter != state.kind_filter {
            state.kind_filter = filter;
        }
        let rows: Vec<(usize, String, String)> = state
            .clips_of_kind(state.kind_filter)
            .map(|(index, clip)| {
                let mut label = clip.name.clone();
                if let Some((request, name)) = clip.request {
                    label.push_str(&format!("  ·  reached by request {request} \"{name}\""));
                }
                let detail = format!(
                    "{} · {:.1} frames · {} tracks · {} channels{}{}",
                    clip.address,
                    clip.duration,
                    clip.tracks,
                    clip.channels,
                    if clip.channels_wrap { " · wraps" } else { "" },
                    if clip.travels { " · travels" } else { "" },
                );
                (index, label, detail)
            })
            .collect();
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, label, detail) in &rows {
                    let selected = state.selected_clip == Some(*index);
                    if ui
                        .selectable_label(selected, label)
                        .on_hover_text(detail)
                        .clicked()
                    {
                        chosen = Some(*index);
                    }
                }
            });
        if let Some(index) = chosen {
            state.select_clip(index, state.transport.blend == 0.0);
        }
        let mut blend = state.transport.blend;
        if ui
            .add(egui::Slider::new(&mut blend, 0.0..=30.0).text("blend frames on switch"))
            .on_hover_text(
                "change animation sub's T: zero is the hard cut the checker's Direct modes pass, and the field request pipeline's own default is 10.0 (switch motion grp lasting,).",
            )
            .changed()
        {
            state.transport.blend = blend;
        }
    });
    ui.collapsing("Lanes", |ui| {
        let lanes = state.lanes;
        ui.small(format!(
            "{} tracks bound, {} unbound, {} channels refused",
            lanes.tracks, lanes.unbound_tracks, lanes.refused_channels
        ));
        ui.small(format!(
            "material / UV / palette: {} texture-controller writes, {} nodes with UV lanes",
            lanes.texture_writes, lanes.uv_nodes
        ));
        ui.small(format!(
            "morph: {} writes ({} from the face lane)",
            lanes.morph_writes, lanes.face_writes
        ));
        match face {
            Some((expressions, channels, requested, current)) => {
                ui.small(format!(
                    "face: {expressions} expressions, {channels} bound channels, current {current}"
                ));
                let mut wanted = requested;
                let top = expressions.saturating_sub(1) as u8;
                if ui
                    .add(egui::Slider::new(&mut wanted, 0..=top.max(1)).text("expression"))
                    .on_hover_text("request face, applied by Process.")
                    .changed()
                {
                    state.request_face(wanted);
                }
            }
            None => {
                ui.weak("face: this package carries no expression data or no MorphObject node.");
            }
        }
        match state.session.as_ref() {
            Some(rig) => {
                let report = state.session_report;
                ui.small(format!(
                    "connect dynamics: {} managers, {} joints, {} solver outputs, {} of them on a \
                     track of the running clip, {} node matrices installed through \
                     ScenePose::set_dynamics_matrix",
                    report.dynamics_managers,
                    report.dynamics_joints,
                    report.dynamics_overrides,
                    report.dynamics_applied,
                    report.dynamics_matrices,
                ));
                ui.small(format!(
                    "head-look: flags {:#04x}, current ({:.3}, {:.3}), {} joints turned; eye control gaze ({:.3}, {:.3})",
                    report.head_look_flags,
                    report.head_look_current[0],
                    report.head_look_current[1],
                    report.head_look_joints,
                    report.gaze[0],
                    report.gaze[1],
                ));
                for note in &rig.notes {
                    ui.small(note);
                }
            }
            None => {
                ui.small(
                    "Not driven: connect dynamics, eye control and the neck IK. They are session state and reach a picture only through a Run's published pose; turn 'engine session' on in the transport to run one.",
                );
            }
        }
    });
    ui.collapsing("Transform", |ui| {
        ui.small(
            "The checker offers a Y translate (L1+L2 with D-pad up/down, 3.0 a frame) and an absolute yaw from the right stick (atan2), plus a one-shot 'position zero'. All three axes are editable here; the root is composed by make matrix through placement_matrix.",
        );
        let mut transform = state.transform;
        let mut changed = false;
        for (axis, name) in ["x", "y", "z"].iter().enumerate() {
            if let Some(value) = transform.position.get_mut(axis) {
                changed |= ui
                    .add(
                        egui::DragValue::new(value)
                            .speed(1.0)
                            .prefix(format!("{name} : ")),
                    )
                    .changed();
            }
        }
        for (axis, name) in ["pitch", "yaw", "roll"].iter().enumerate() {
            if let Some(value) = transform.rotation.get_mut(axis) {
                changed |= ui
                    .add(
                        egui::DragValue::new(value)
                            .speed(1.0)
                            .range(-180.0..=180.0)
                            .suffix("°")
                            .prefix(format!("{name} : ")),
                    )
                    .changed();
            }
        }
        if ui.button("position zero").clicked() {
            transform = ModelTransform::default();
            changed = true;
        }
        if changed {
            state.transform = transform;
            state.touch();
        }
    });
    ui.collapsing(format!("Nodes ({})", node_rows.len()), |ui| {
        ui.small(
            "Hiding a node is the legacy Python viewer's node tree (model_viewer.py --hide/--only) expressed as ScenePackage::hidden_nodes, the same list a map entry script's set bg visibility resolves into.",
        );
        ui.horizontal(|ui| {
            if ui.button("show all").clicked() {
                state.show_all_nodes();
            }
            ui.weak(format!("{} hidden", state.hidden.len()));
        });
        let mut toggles: Vec<(usize, u32, bool)> = Vec::new();
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for row in &node_rows {
                    let mut shown = !state.hidden.contains(&(row.tree, row.index));
                    if ui
                        .checkbox(&mut shown, format!("{}  [{}]", row.name, row.index))
                        .on_hover_text(format!("FSS tree {} · category {}", row.tree, row.category))
                        .changed()
                    {
                        toggles.push((row.tree, row.index, !shown));
                    }
                }
            });
        for (tree, node, hidden) in toggles {
            state.set_hidden(tree, node, hidden);
        }
    });
}

// ---------------------------------------------------------------------------
// Headless posing, for the capture path and the loop check
// ---------------------------------------------------------------------------

pub fn tree_segment_offset(package: &[u8]) -> io::Result<usize> {
    let segments = chain::segments(package, NODE_LIMIT)?;
    segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .map(|segment| segment.offset)
        .ok_or_else(|| other("package carries no FSS tree to pose"))
}

pub fn pose_package(
    package: &[u8],
    clip: &[u8],
    frame: f32,
    cancel_root: bool,
) -> io::Result<(ScenePose, usize)> {
    let tree_offset = tree_segment_offset(package)?;
    let segments = chain::segments(package, NODE_LIMIT)?;
    let segment = segments
        .iter()
        .find(|segment| segment.offset == tree_offset)
        .ok_or_else(|| other("the posed FSS segment vanished"))?;
    let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
    let animation = fas::parse(clip, NODE_LIMIT, fas::Limits::default())?
        .ok_or_else(|| other("clip carries no HFAS header"))?;
    let pose = if cancel_root {
        ScenePose::sample_actor(&tree, tree_offset, &animation, frame, false)?
    } else {
        ScenePose::sample(&tree, tree_offset, &animation, frame, false)?
    };
    Ok((pose, tree_offset))
}

// ---------------------------------------------------------------------------
// The headless session, for the capture path and the evidence runs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipReference {
    pub disk: u32,
    pub kind: u32,
    pub entry: u32,
    pub member: u32,
}

impl ClipReference {
    /// Parse `1207#1.43/6`.
    pub fn parse(address: &str) -> io::Result<Self> {
        let bad = || {
            other(format!(
                "{address} is not a disk#kind.entry/member clip address"
            ))
        };
        let (disk, tail) = address.split_once('#').ok_or_else(bad)?;
        let (region, member) = tail.split_once('/').ok_or_else(bad)?;
        let (kind, entry) = region.split_once('.').ok_or_else(bad)?;
        // A member may carry a `~variant` suffix; the Kods slot is the number.
        let member = member.split('~').next().unwrap_or(member);
        Ok(Self {
            disk: disk.parse().map_err(|_| bad())?,
            kind: kind.parse().map_err(|_| bad())?,
            entry: entry.parse().map_err(|_| bad())?,
            member: member.parse().map_err(|_| bad())?,
        })
    }

    #[must_use]
    pub fn index(self) -> u32 {
        self.member / 2
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PaletteCaptureRequest {
    pub node: usize,
    pub index: u32,
    pub duration: u32,
    pub from: Option<f32>,
    pub to: f32,
}

/// What a session-driven capture asks for.
#[derive(Debug, Clone)]
pub struct SessionCaptureRequest {
    pub entity: u32,
    /// The model package's own VFS address; its kind-0 entry is the selector.
    pub model: String,
    /// The clip, or `None` to publish the actor with no clip running.
    pub clip: Option<ClipReference>,

    pub sub_clip: Option<ClipReference>,

    pub palette: Option<PaletteCaptureRequest>,

    pub runs: u32,
    /// `+0x08`: `-1` loops for ever, `0` plays once.
    pub repeats: i32,
    /// `+0x14`.
    pub play_speed: f32,

    pub look_target: Option<[f32; 3]>,

    pub dynamics: bool,

    pub face: Option<u8>,

    pub blink: Option<u8>,

    pub mouth: Option<(u8, u8)>,
    /// Inspection-only: advance once from the final Run, restore its World
    /// checkpoint, then publish the restored frame for a GPU equality gate.
    pub restore_probe: bool,
}

impl SessionCaptureRequest {
    /// One actor, one clip, sixty Runs, everything else at its engine default.
    #[must_use]
    pub fn new(entity: u32, model: String, clip: Option<ClipReference>, runs: u32) -> Self {
        Self {
            entity,
            model,
            clip,
            sub_clip: None,
            palette: None,
            runs,
            repeats: -1,
            play_speed: 1.0,
            look_target: None,
            dynamics: true,
            face: None,
            blink: None,
            mouth: None,
            restore_probe: false,
        }
    }
}

/// What one session-driven capture produced.
pub struct SessionCapture {
    pub pose: ScenePose,
    pub tree_offset: usize,
    /// Exact live SPF/FPS palette records from the selected actor owner.
    pub node_palette_morphs: Vec<lycoris_engine::session::NodePaletteMorphPresentation>,
    pub texture_modifiers: Vec<lycoris_engine::session::NodeTextureModifierPresentation>,
    pub report: SessionReport,
    /// One line a report prints, with the counters the picture was built from.
    pub summary: String,
}

pub fn session_pose_package(
    game_path: &Path,
    package: &[u8],
    request: &SessionCaptureRequest,
) -> io::Result<SessionCapture> {
    let mut rig = build_session(game_path, request.entity, &request.model, request.dynamics)?;
    if request.sub_clip.is_some() {
        if request.runs == 0 {
            return Err(other("sub-animation capture needs at least one model Run"));
        }

        rig.session.run()?;
    }
    if let Some(clip) = request.clip {
        let set = ActorSession::animation_set(clip.kind, clip.entry);
        rig.session.load_animation_set(rig.slot, set)?;
        rig.session.switch_direct(
            rig.slot,
            clip.index(),
            behaviour::REPLACE,
            request.repeats,
            0.0,
            0.0,
            request.play_speed,
            0.0,
        )?;
    }
    if let Some(sub) = request.sub_clip {
        let set = ActorSession::animation_set(sub.kind, sub.entry);
        rig.session
            .load_animation_set(VIEWER_SUB_ANIMATION_SLOT, set)?;
        rig.session.sub_animation(
            VIEWER_SUB_ANIMATION_SLOT,
            sub.index(),
            behaviour::REPLACE,
            request.repeats,
            0.0,
            0.0,
            request.play_speed,
            0.0,
        )?;
    }
    if let Some(target) = request.look_target {
        // Continuous: a capture point a report names stands for the whole run.
        rig.session.look_at(target, -1.0)?;
    }
    if request.face.is_some() || request.blink.is_some() || request.mouth.is_some() {
        let mut face = rig.session.face_request();
        face.face_number = request.face.or(face.face_number);
        face.blink = request.blink.or(face.blink);
        face.mouth = request
            .mouth
            .map(|(kind, first)| (kind, first, 0xFF))
            .or(face.mouth);
        rig.session.set_face_request(face);
    }
    if let Some(palette) = request.palette {
        if request.runs == 0 {
            return Err(other(
                "palette capture needs at least one model initialization Run",
            ));
        }
        // The selected-model SAF/texture owner is installed by the first actor
        // animation Run. Issue the native command against that live handler,
        // then publish its immediate write (or advance remaining ramp Runs).
        rig.session.run()?;
        rig.session.play_palette_morph(
            palette.node,
            palette.index,
            palette.duration,
            palette.from,
            palette.to,
        )?;
        rig.session.advance(request.runs - 1)?;
    } else {
        rig.session.advance(request.runs)?;
    }
    if request.restore_probe {
        let checkpoint = rig.session.checkpoint();
        rig.session.run()?;
        rig.session.restore(checkpoint)?;
    }
    let frame = rig
        .session
        .frame()
        .ok_or_else(|| other("the session published no actor; the create was refused"))?;
    let node_palette_morphs = rig
        .session
        .world()
        .actors
        .get(frame.actor)
        .and_then(|actor| actor.animation.colours.as_ref().map(|model| (actor, model)))
        .map_or_else(Vec::new, |(actor, model)| {
            model
                .layout
                .nodes
                .iter()
                .filter_map(|node| {
                    matches!(
                        node.destination,
                        lycoris_engine::animation_colour::ColourDestination::Mesh(_)
                    )
                    .then_some(node.object)
                })
                .flat_map(|mesh| {
                    actor
                        .animation
                        .texture_modifiers
                        .palette_values_for_mesh(mesh)
                        .map(
                            |value| lycoris_engine::session::NodePaletteMorphPresentation {
                                mesh: value.mesh,
                                segment_offset: value.segment_offset,
                                record_offset: value.record_offset,
                                slot: value.slot,
                                id: value.id,
                                variant: value.variant,
                                value: value.value,
                            },
                        )
                })
                .collect()
        });
    let texture_modifiers = rig
        .session
        .world()
        .actors
        .get(frame.actor)
        .and_then(|actor| actor.animation.colours.as_ref().map(|model| (actor, model)))
        .map_or_else(Vec::new, |(actor, model)| {
            model
                .layout
                .nodes
                .iter()
                .filter_map(|node| {
                    matches!(
                        node.destination,
                        lycoris_engine::animation_colour::ColourDestination::Mesh(_)
                    )
                    .then_some(node.object)
                })
                .flat_map(|mesh| {
                    actor
                        .animation
                        .texture_modifiers
                        .texture_values_for_mesh(mesh)
                        .map(
                            |value| lycoris_engine::session::NodeTextureModifierPresentation {
                                mesh: value.mesh,
                                segment_offset: value.segment_offset,
                                record_offset: value.record_offset,
                                slot: value.slot,
                                id: value.id,
                                name: value.name,
                                initial: value.initial,
                                value: value.value,
                            },
                        )
                })
                .collect()
        });
    let tree_offset = tree_segment_offset(package)?;
    let segments = chain::segments(package, NODE_LIMIT)?;
    let segment = segments
        .iter()
        .find(|segment| segment.offset == tree_offset)
        .ok_or_else(|| other("the posed FSS segment vanished"))?;
    let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
    let published = frame
        .pose
        .as_ref()
        .ok_or_else(|| other("the animation stage sampled no pose for the actor"))?;
    let actor = PublishedActor {
        pose: published,
        head_look: Some(&frame.head_look),
        eye_uv: frame.eye_uv.as_ref(),
        face: frame.face.as_ref(),
    };
    let (mut pose, stats) = ScenePose::from_published(&tree, tree_offset, &actor)?;
    let mut seen_uv = std::collections::BTreeSet::new();
    for row in &texture_modifiers {
        if row.mesh.tree_offset != tree_offset {
            continue;
        }
        if let lycoris_engine::animation_texture_modifier::TextureModifierValue::UvShift { lanes } =
            row.value
        {
            if seen_uv.insert(row.mesh.node) {
                pose.set_node_uv_modifier(
                    tree_offset,
                    tree.nodes.len(),
                    row.mesh.node,
                    lanes.map(f32::from_bits),
                )?;
            }
        }
    }
    if let Some(output) = frame.eye_uv.as_ref() {
        lycoris_render::published::apply_eye_uv(&mut pose, &tree, tree_offset, output)?;
    }
    let report = SessionReport {
        tick: frame.tick,
        dynamics_managers: frame.dynamics_managers,
        dynamics_joints: frame.dynamics_joints,
        dynamics_overrides: frame.dynamics_overrides,
        dynamics_applied: frame.dynamics_applied,
        dynamics_matrices: published.dynamics.len(),
        head_look_flags: frame.head_look.flags,
        head_look_current: frame.head_look.current,
        head_look_joints: frame.head_look.joints,
        gaze: frame.head_look.gaze,
        face_weights: frame.face.as_ref().map_or(0, |face| face.weights.len()),
        face_number: frame.face.as_ref().map_or(0, |face| face.face_number),
        sub_running: frame.sub_clip.is_some(),
        sub_frame: frame.sub_frame,
        sub_tracks: frame.sub_overlay.tracks,
        sub_lanes: frame.sub_overlay.lanes,
    };
    let summary = format!(
        "Model session: run {}, counter {:.3}, {} tracks bound ({} unbound), {} channels refused, {} morph writes ({} from face morph total control), dynamics {} managers / {} joints / {} outputs / {} on tracks / {} node matrices installed, head-look flags {:#04x} current ({:.4}, {:.4}) over {} joints, gaze ({:.4}, {:.4}), sub motion {}",
        frame.tick,
        frame.counter,
        stats.bound,
        stats.unbound,
        stats.refusals,
        pose.morph_writes().len(),
        stats.morph_weights,
        report.dynamics_managers,
        report.dynamics_joints,
        report.dynamics_overrides,
        report.dynamics_applied,
        report.dynamics_matrices,
        report.head_look_flags,
        report.head_look_current[0],
        report.head_look_current[1],
        report.head_look_joints,
        report.gaze[0],
        report.gaze[1],
        if report.sub_running {
            format!(
                "frame {:.3}, {} tracks / {} lanes overlaid",
                report.sub_frame, report.sub_tracks, report.sub_lanes
            )
        } else {
            "none".to_owned()
        },
    );
    Ok(SessionCapture {
        node_palette_morphs,
        texture_modifiers,
        pose,
        tree_offset,
        report,
        summary,
    })
}

/// What one clip's loop boundary does, measured rather than asserted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoopBoundary {
    pub duration: f32,

    pub end_frame: f32,
    /// The largest per-node position difference between the pose at the end
    /// frame and the pose at the start frame the loop rewinds to.
    pub position_delta: f32,
    /// The same for rotation, in degrees, through
    /// `lycoris_assets::motion::quaternion_angle`.
    pub rotation_degrees: f32,
    /// Nodes both poses wrote, which is what the two numbers are over.
    pub compared_nodes: usize,
    /// What the **drawn** root node moves by across the clip. Zero under the
    /// cancel, because the travel went to the motion proxy instead.
    pub drawn_root_travel: [f32; 3],
    /// The same clip's travel with the cancel off: the authored root motion.
    pub authored_root_travel: [f32; 3],
}

impl LoopBoundary {
    /// The engine's own match threshold for two poses,
    /// `lycoris_assets::motion::POSE_MATCH_DEGREES`.
    #[must_use]
    pub fn seamless(&self) -> bool {
        self.rotation_degrees <= lycoris_assets::motion::POSE_MATCH_DEGREES
            && self.position_delta <= 1.0e-3
    }
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "loop boundary: duration {:.3}, end frame {:.3}, {} nodes compared; \
             |Δposition| {:.6}, |Δrotation| {:.6}°, seamless {}; drawn root travel {:?}, \
             authored root travel {:?}",
            self.duration,
            self.end_frame,
            self.compared_nodes,
            self.position_delta,
            self.rotation_degrees,
            self.seamless(),
            self.drawn_root_travel,
            self.authored_root_travel,
        )
    }
}

pub fn loop_boundary(package: &[u8], clip: &[u8], start_frame: f32) -> io::Result<LoopBoundary> {
    let animation_bytes = clip;
    let duration = {
        let parsed = fas::parse(animation_bytes, NODE_LIMIT, fas::Limits::default())?
            .ok_or_else(|| other("clip carries no HFAS header"))?;
        parsed.duration
    };
    let end_frame = if duration == 0.0 { 1.0 } else { duration };
    let (start, _) = pose_package(package, clip, start_frame, true)?;
    let (end, _) = pose_package(package, clip, end_frame, true)?;
    let mut position_delta = 0.0f32;
    let mut rotation_degrees = 0.0f32;
    let mut compared_nodes = 0usize;
    for index in 0..start.node_count().max(end.node_count()) {
        let a = start.node(index);
        let b = end.node(index);
        match (a.position, b.position) {
            (Some(first), Some(last)) => {
                compared_nodes += 1;
                for axis in 0..3 {
                    let delta = (last.get(axis).copied().unwrap_or_default()
                        - first.get(axis).copied().unwrap_or_default())
                    .abs();
                    position_delta = position_delta.max(delta);
                }
            }
            _ => continue,
        }
        if let (Some(first), Some(last)) = (a.rotation, b.rotation) {
            rotation_degrees =
                rotation_degrees.max(lycoris_assets::motion::quaternion_angle(first, last));
        }
    }
    let drawn_root_travel = root_travel(package, clip, start_frame, end_frame, true)?;
    let authored_root_travel = root_travel(package, clip, start_frame, end_frame, false)?;
    Ok(LoopBoundary {
        duration,
        end_frame,
        position_delta,
        rotation_degrees,
        compared_nodes,
        drawn_root_travel,
        authored_root_travel,
    })
}

pub fn pair_boundary(package: &[u8], first: &[u8], next: &[u8]) -> io::Result<LoopBoundary> {
    let duration = fas::parse(first, NODE_LIMIT, fas::Limits::default())?
        .ok_or_else(|| other("clip carries no HFAS header"))?
        .duration;
    let end_frame = if duration == 0.0 { 1.0 } else { duration };
    let (end, _) = pose_package(package, first, end_frame, true)?;
    let (start, _) = pose_package(package, next, 0.0, true)?;
    let mut position_delta = 0.0f32;
    let mut rotation_degrees = 0.0f32;
    let mut compared_nodes = 0usize;
    for index in 0..start.node_count().max(end.node_count()) {
        let a = end.node(index);
        let b = start.node(index);
        if let (Some(one), Some(two)) = (a.position, b.position) {
            compared_nodes += 1;
            for axis in 0..3 {
                let delta = (two.get(axis).copied().unwrap_or_default()
                    - one.get(axis).copied().unwrap_or_default())
                .abs();
                position_delta = position_delta.max(delta);
            }
        }
        if let (Some(one), Some(two)) = (a.rotation, b.rotation) {
            rotation_degrees =
                rotation_degrees.max(lycoris_assets::motion::quaternion_angle(one, two));
        }
    }
    Ok(LoopBoundary {
        duration,
        end_frame,
        position_delta,
        rotation_degrees,
        compared_nodes,
        drawn_root_travel: root_travel(package, first, 0.0, end_frame, true)?,
        authored_root_travel: root_travel(package, first, 0.0, end_frame, false)?,
    })
}

/// How far the node the clip's root track binds to moves between two frames.
fn root_travel(
    package: &[u8],
    clip: &[u8],
    first: f32,
    last: f32,
    cancel_root: bool,
) -> io::Result<[f32; 3]> {
    let animation = fas::parse(clip, NODE_LIMIT, fas::Limits::default())?
        .ok_or_else(|| other("clip carries no HFAS header"))?;
    let Some(track) = animation
        .tracks
        .iter()
        .position(|track| track.name_bytes() == b"MoveBox")
    else {
        return Ok([0.0; 3]);
    };
    let (start, _) = pose_package(package, clip, first, cancel_root)?;
    let (end, _) = pose_package(package, clip, last, cancel_root)?;
    let Some(node) = start
        .bindings()
        .iter()
        .find(|binding| binding.track == track)
        .and_then(|binding| binding.node)
    else {
        return Ok([0.0; 3]);
    };
    let before = start.node(node).position.unwrap_or_default();
    let after = end.node(node).position.unwrap_or_default();
    Ok(std::array::from_fn(|axis| {
        after.get(axis).copied().unwrap_or_default() - before.get(axis).copied().unwrap_or_default()
    }))
}

#[cfg(test)]
#[path = "../tests/unit/model_view/tests.rs"]
mod tests;
