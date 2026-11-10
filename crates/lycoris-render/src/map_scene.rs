use crate::{
    paint::PaintList,
    scene::{self, BuildOptions},
};
use lycoris_assets::{lights, map_archive::PreparedMapArchive, transform::ScaleFlagMode};
use lycoris_formats::{
    chain, chain::Segment, dnal, evd, fps, kods::Kods, rlf, ssf, tgil::LightRecord,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

const IDENTITY_MATRIX: lycoris_assets::skin::MatrixRows = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

pub const ZONE_COUNT: u8 = 4;

pub const ZONE_STRIDE: usize = 0xc0;

pub const SCENE_SLOT: usize = 3;

pub const TERRAIN_SLOT: usize = 5;

pub const SCRIPT_SLOT: usize = 2;
/// Slot-2 script 0 is the map-entry hook and is present in every shipped map.
pub const ENTRY_SCRIPT: usize = 0;
/// The D004 reference `RS_BACKGROUND`, recovered from the frozen baseline.
pub const D004_BACKGROUND: [u8; 3] = [33, 36, 43];

pub const DAY_FRAMES: f64 = 120.0;
/// Ticks per day frame; the divisor `day_clock_frame` uses.
pub const DAY_FRAME_TICKS: f64 = 43563.0;

pub const SEEK_MARKER: u8 = 0x0d;

pub const CLOCK_SELECTOR: u8 = 3;

pub const BACKGROUND_VISIBILITY: u8 = 0x47;
/// EVD `play_background_animation`.
pub const PLAY_BACKGROUND_ANIMATION: u8 = 0x45;
/// EVD `conditional_relative_jump`.
pub const CONDITIONAL_JUMP: u8 = 0x02;
/// EVD `end_script`.
pub const END_SCRIPT: u8 = 0xff;

pub const MARKER_KEY_MASK: u32 = 0x000f_ffff;

pub const NAME_COMPARE_LIMIT: usize = 16;

/// Bounds on every array this module walks. All are tool policy: the engine is
/// handed sized buffers by a loader that makes none of these tests.
#[derive(Debug, Clone, Copy)]
pub struct MapSceneLimits {
    pub segments: usize,
    pub nodes: usize,
    pub commands: usize,
    pub lights: usize,
    pub groups: usize,
    pub triangles: usize,
    pub height_samples: usize,
    pub script_bytes: usize,
    pub scripts: usize,
    pub script_commands: usize,
    pub markers: usize,
}

impl Default for MapSceneLimits {
    fn default() -> Self {
        Self {
            segments: 65536,
            nodes: 65536,
            commands: 65536,
            lights: 4096,
            groups: 255,
            triangles: 4_000_000,
            height_samples: 4_000_000,
            script_bytes: 8 * 1024 * 1024,
            scripts: 4096,
            script_commands: 262_144,
            markers: 4096,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroupKind {
    Normal,
    Event,
    Camera,
    Zone,
}

impl GroupKind {
    pub fn from_flags(flags: u16) -> Option<Self> {
        match flags & 7 {
            0 => Some(Self::Normal),
            1 => Some(Self::Event),
            2 => Some(Self::Camera),
            3 => Some(Self::Zone),
            _ => None,
        }
    }
    pub fn index(self) -> usize {
        match self {
            Self::Normal => 0,
            Self::Event => 1,
            Self::Camera => 2,
            Self::Zone => 3,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "RLF_Normal",
            Self::Event => "RLF_Event",
            Self::Camera => "RLF_Camera",
            Self::Zone => "RLF_Zone",
        }
    }
}

/// Which RLF2 group kinds this build contributes to the static scene.
///
/// The engine attaches every kind; this is an **inspection switch**, stated in
/// the report, so a caller that wants only the walkable ground says so instead
/// of filtering the result afterwards. Selection never reorders: groups stay in
/// RLF2 directory order and an unselected group is still reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupSelection {
    kinds: [bool; 4],
}

impl Default for GroupSelection {
    fn default() -> Self {
        Self::all()
    }
}

impl GroupSelection {
    pub fn all() -> Self {
        Self { kinds: [true; 4] }
    }
    pub fn none() -> Self {
        Self { kinds: [false; 4] }
    }
    pub fn with(mut self, kind: GroupKind) -> Self {
        self.kinds[kind.index()] = true;
        self
    }
    pub fn selects(&self, kind: GroupKind) -> bool {
        self.kinds[kind.index()]
    }
    /// The selected kinds in ascending kind order.
    pub fn selected(&self) -> Vec<GroupKind> {
        [
            GroupKind::Normal,
            GroupKind::Event,
            GroupKind::Camera,
            GroupKind::Zone,
        ]
        .into_iter()
        .filter(|kind| self.selects(*kind))
        .collect()
    }
}

/// The viewer backdrop `RS_BACKGROUND` names. Not a geometry selector; see the
/// module documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackgroundColour {
    pub rgb: [u8; 3],
}

impl Default for BackgroundColour {
    fn default() -> Self {
        Self {
            rgb: D004_BACKGROUND,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScaleFlagPolicy {
    #[default]
    Archive,
    /// Force `ScaleFlagMode::ForceInherit` regardless of the record.
    ForceInherit,
}

pub fn package_scale_flag_mode(
    segments: &[Segment<'_>],
    limits: &MapSceneLimits,
) -> io::Result<ScaleFlagMode> {
    Ok(
        crate::ambient::seed_from_package(segments, limits.nodes, limits.commands)?
            .scale_flag_mode(),
    )
}

/// Which slot-2 script supplies the spawn visibility overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScriptVisibility {
    /// Authored FSS visibility only.
    Ignore,
    /// Slot-2 script 0, the map-entry hook.
    #[default]
    EntryScript,
    /// A named slot-2 script.
    Script(usize),
}

/// Everything that changes which records, groups or lights a map scene holds.
#[derive(Debug, Clone)]
pub struct MapSceneOptions {
    /// The `BGDATINFO` zone this scene occupies, `0..4`. Reported, not used to
    /// address anything: one call prepares one zone's archive.
    pub zone: u8,

    pub zone_selection: ZoneSelection,
    /// The `model_index` of this zone's first FSS tree. Later trees increment.
    pub model_index_base: u32,
    pub background: BackgroundColour,
    pub groups: GroupSelection,
    /// The `0..120` day-clock frame the schedule band is chosen for.
    pub day_frame: f64,
    pub script_visibility: ScriptVisibility,
    /// Which scale-flag word this map's hierarchy objects are composed with.
    /// This module evaluates no matrices; it resolves the policy against the
    /// archive and states the answer in the report, so the caller that does
    /// evaluate them uses the archive's own reading rather than a default.
    pub scale_flags: ScaleFlagPolicy,
    /// Per-tree record selection; `model_index` is overwritten per placement.
    pub build: BuildOptions,
    pub limits: MapSceneLimits,
}

impl Default for MapSceneOptions {
    fn default() -> Self {
        Self {
            zone: 0,
            zone_selection: ZoneSelection::Unapplied,
            model_index_base: 0,
            background: BackgroundColour::default(),
            groups: GroupSelection::all(),
            day_frame: 0.0,
            script_visibility: ScriptVisibility::default(),
            scale_flags: ScaleFlagPolicy::default(),
            build: BuildOptions::default(),
            limits: MapSceneLimits::default(),
        }
    }
}

/// The decoded archive slots one static map scene reads. Block 0 of each SLZ
/// chain, per the existing `map_archive` policy; a second block has never been
/// needed and would be a finding, not a silent concatenation.
#[derive(Debug, Clone, Copy)]
pub struct MapSlots<'a> {
    pub map: u32,
    /// Slot 3, the scene chain.
    pub scene: &'a [u8],
    /// Slot 5, the `RLF2` landscape.
    pub terrain: Option<&'a [u8]>,
    /// Slot 2, the nested Kods of `EVD\1` scripts.
    pub scripts: Option<&'a [u8]>,
}

/// One thing the build could not answer, named rather than guessed.
#[derive(Debug, Clone)]
pub struct Unsupported {
    pub stage: &'static str,
    pub tree: Option<usize>,
    pub node: Option<u32>,
    pub reason: String,
}

/// A node this scene does not draw, and why.
#[derive(Debug, Clone)]
pub struct HiddenNode {
    pub node_index: u32,
    pub name: Option<String>,
}

/// One scene-tree node needed to replay live background visibility without
/// reparsing the map every Run.
#[derive(Debug, Clone)]
pub struct RuntimeVisibilityNode {
    pub node_index: u32,
    pub parent: Option<u32>,
    pub name: Option<Vec<u8>>,
    /// The tree entry's +0x0E category and +0x0F type, which decide whether
    /// the slot's SetNoRenderFlag (USA 239020) reaches the object.
    pub class: (u8, u8),

    pub object_flags: u16,
    /// The node's evaluated world matrix, when the hierarchy evaluator visits
    /// its class. `None` for the classes
    /// `lycoris_assets::transform::composes_hierarchy_matrix` refuses, which
    /// the facing gate then cannot test and therefore never rejects.
    pub world: Option<lycoris_assets::skin::MatrixRows>,

    pub local_sphere: Option<([f32; 3], f32)>,
}

#[derive(Debug, Clone)]
pub struct MapLight {
    pub tree_index: usize,
    pub node_index: u32,
    pub segment_index: usize,
    pub name: Option<String>,
    pub target_node: Option<u32>,
    /// Authored roll from node `+0x24`, kept as bits so negative zero survives.
    pub target_roll_bits: Option<u32>,
    pub record: LightRecord,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZoneSelection {
    #[default]
    Unapplied,

    Zone(u8),
}

/// One FSS tree of the slot-3 chain, placed.
#[derive(Debug)]
pub struct Placement {
    /// The paint-order tie-break key, `model_index_base + tree ordinal`.
    pub model_index: u32,
    /// The tree's ordinal among the chain's `FSS\0` segments.
    pub tree_index: usize,
    /// Its index in the chain's segment array.
    pub segment_index: usize,
    pub nodes: usize,
    pub list: PaintList,
    pub hidden_at_spawn: Vec<HiddenNode>,
    pub hidden_by_script: Vec<HiddenNode>,

    pub visibility_nodes: Vec<RuntimeVisibilityNode>,

    pub hidden_by_zone: Vec<HiddenNode>,
    /// Every `"Zone"`-prefixed node of this tree, in node order, with the
    /// digit list its name carries. Reported whatever the selection is, so a
    /// map that cannot be affected by the zone rule says so with a count.
    pub zone_nodes: Vec<HiddenNode>,
    pub lights: Vec<MapLight>,
    /// Type-7 nodes with a `PRGL` (native "LGRP") record, and the members
    /// each level shows.
    pub lod_groups: Vec<LodGroup>,
}

/// One CLodGroup. CSsfHandler::CreateTree USA 23A864..23A8A0 copies the
/// `LGRP` payload's level count and per-level `[min, max)` screen ratios
/// (`+0x04`/`+0x24`); 23EB68..23EBD8 then registers each child of the
/// group's authored child array, in that order, as one level: the level
/// starts at the member count so far and SetLodMember 238C30 adds the
/// child's subtree, every member hidden (`+0x6C` 0x08).
#[derive(Debug, Clone, PartialEq)]
pub struct LodGroup {
    pub node_index: u32,
    /// The group's `+0x20` as CreateTree leaves it: its authored position
    /// plus its first member's (`lycoris_assets::transform::LodPlacement`).
    /// CLodGroup::Run 1E6A30 takes this local position through the view
    /// matrix as if it were a world point.
    pub point: [f32; 3],
    pub levels: Vec<LodLevel>,
    /// Members past CLodGroup::AddChild's 64 slots (1E6BE0): SetLodMember
    /// still hid them, and Run never shows them again.
    pub never_shown: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LodLevel {
    pub min: f32,
    pub max: f32,
    /// The level's members, in SetLodMember's pre-order walk.
    pub nodes: Vec<u32>,
}

/// The eight-slot `LGRP` record: count, then `min[8]`, then `max[8]`.
const LGRP_LEVEL_SLOTS: usize = 8;

/// CLodGroup::AddChild 1E6BE0: `slti at, v1, 0x40`.
const LOD_MEMBER_SLOTS: usize = 64;

fn lod_groups(tree: &ssf::Tree<'_>, segments: &[Segment<'_>]) -> io::Result<Vec<LodGroup>> {
    let mut groups = Vec::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        // CreateTree builds a CLodGroup for category 1, type 7 (23A750).
        if node.category() != 1 || node.node_type() != 7 {
            continue;
        }
        let Some(segment) = node.referenced_segment(segments)? else {
            continue;
        };
        let segment = &segments[segment];
        // The chain tag reads `PRGL` (the native "LGRP" word, byte-reversed).
        if segment.magic != *b"PRGL" {
            continue;
        }
        let reader = lycoris_formats::reader::Reader::new(segment.payload());
        let word = |offset: usize| reader.u32(offset).map_err(io::Error::other);
        let count = usize::try_from(word(0)?)
            .map_err(io::Error::other)?
            .min(LGRP_LEVEL_SLOTS);
        let mut members = Vec::new();
        let mut never_shown = Vec::new();
        let mut boundaries = Vec::new();
        for child in tree.child_array(index) {
            boundaries.push(members.len());
            lod_members(tree, child, &mut members, &mut never_shown, 0)?;
        }
        boundaries.push(members.len());
        let mut levels = Vec::new();
        for (level, range) in boundaries.windows(2).enumerate() {
            let (min, max) = if level < count {
                (
                    f32::from_bits(word(4 + 4 * level)?),
                    f32::from_bits(word(0x24 + 4 * level)?),
                )
            } else {
                // Run 1E6AC8 tests only `count` ranges; a later child can
                // never be selected.
                (f32::INFINITY, f32::INFINITY)
            };
            levels.push(LodLevel {
                min,
                max,
                nodes: members[range[0]..range[1]].to_vec(),
            });
        }
        groups.push(LodGroup {
            node_index: u32::try_from(index).map_err(io::Error::other)?,
            point: lycoris_assets::transform::created_local_transform(tree, index)?.position,
            levels,
            never_shown,
        });
    }
    Ok(groups)
}

/// CSsfHandler::SetLodMember 238C30: a modifier record (handler byte 0, set
/// only by CreateTree's modifier branch for category 0/2 types 0x40..0x47)
/// stops the walk with its subtree; any other node joins (AddChild, up to 64)
/// and the walk recurses over its authored child array.
fn lod_members(
    tree: &ssf::Tree<'_>,
    index: usize,
    members: &mut Vec<u32>,
    never_shown: &mut Vec<u32>,
    depth: usize,
) -> io::Result<()> {
    // The native walk has no guard; a cyclic child list would never end.
    if depth > tree.nodes.len() {
        return Ok(());
    }
    let Some(node) = tree.nodes.get(index) else {
        return Ok(());
    };
    if matches!(node.category(), 0 | 2) && (0x40..=0x47).contains(&node.node_type()) {
        return Ok(());
    }
    let id = u32::try_from(index).map_err(io::Error::other)?;
    if members.len() < LOD_MEMBER_SLOTS {
        members.push(id);
    } else {
        never_shown.push(id);
    }
    for child in tree.child_array(index) {
        lod_members(tree, child, members, never_shown, depth + 1)?;
    }
    Ok(())
}

/// One RLF2 group of the slot-5 landscape.
#[derive(Debug, Clone)]
pub struct TerrainRecord {
    /// Directory order.
    pub group: usize,
    pub kind: Option<GroupKind>,
    pub id: u8,
    pub flags: u16,
    pub triangles: usize,
    pub edges: usize,

    pub origin: [f32; 3],
    /// `flags & 0x8000`: authored disabled.
    pub disabled: bool,
    pub selected: bool,
    pub attachment: Option<TerrainAttachment>,
}

#[derive(Debug, Clone)]
pub struct TerrainAttachment {
    pub tree_index: usize,
    pub node_index: u32,
    pub name: Option<String>,
    /// The flag `0x40` the engine writes on the bound object.
    pub disabled: bool,

    pub visibility: f32,
}

/// One `DNAL` grid of the slot-3 chain.
#[derive(Debug, Clone, Copy)]
pub struct HeightGrid {
    pub segment_index: usize,
    pub stride: i32,
    pub rows: i32,
    pub samples: usize,
}

/// One world-clock band: everything the script does from `second` until the
/// next marker.
#[derive(Debug, Clone)]
pub struct DayBand {
    /// Marker key = seconds into the game day, `0..86400`.
    pub second: u32,
    pub marker_offset: usize,
    /// `play_background_animation` names, in stream order.
    pub plays: Vec<String>,
    /// Every other opcode the band reached, by number.
    pub other_opcodes: BTreeSet<u8>,
}

/// One slot-2 script that bands the world clock.
#[derive(Debug, Clone)]
pub struct DaySchedule {
    pub script: usize,
    /// `arg >> 5` of the first clock `seek_marker`.
    pub marker_type: u32,
    /// `(arg >> 3) & 1`.
    pub advance_if_lower: bool,
    /// Ascending by `second`.
    pub bands: Vec<DayBand>,
    /// The band [`MapSceneOptions::day_frame`] selects.
    pub selected_band: Option<usize>,
}

impl DaySchedule {
    pub fn band_at(&self, second: f64) -> Option<usize> {
        if !second.is_finite() {
            return None;
        }
        let mut chosen = None;
        for (index, band) in self.bands.iter().enumerate() {
            if second < f64::from(band.second) {
                break;
            }
            chosen = Some(index);
        }
        chosen
    }

    pub fn band_at_day_frame(&self, day_frame: f64) -> Option<usize> {
        self.band_at(day_frame_second(day_frame))
    }
}

/// The world-clock second an explicit day frame names, through the integer
/// tick. See [`DaySchedule::band_at_day_frame`].
pub fn day_frame_second(day_frame: f64) -> f64 {
    if !day_frame.is_finite() {
        return f64::NAN;
    }
    (day_frame.rem_euclid(DAY_FRAMES) * DAY_FRAME_TICKS).round() / 60.0
}

/// Counts a caller can compare without walking the scene itself.
#[derive(Debug, Clone, Default)]
pub struct MapSceneReport {
    pub map: u32,
    pub zone: u8,
    pub trees: usize,
    /// Draw items over every placement.
    pub objects_placed: usize,
    /// Distinct `(tree, node)` pairs that produced at least one item.
    pub nodes_placed: usize,
    pub hidden_at_spawn: usize,
    pub hidden_by_script: usize,

    pub zone_nodes: usize,
    /// Nodes [`MapSceneOptions::zone_selection`] removed. Zero under
    /// [`ZoneSelection::Unapplied`].
    pub hidden_by_zone: usize,
    pub terrain_groups: usize,
    pub terrain_groups_selected: usize,
    pub terrain_triangles: usize,
    pub terrain_attached: usize,
    pub height_grids: usize,
    pub height_samples: usize,
    pub lights: usize,
    pub shadow_lights: usize,
    pub schedules: usize,
    pub schedule_bands: usize,
    /// The band the explicit day frame selected on the first schedule.
    pub selected_band_second: Option<u32>,
    pub day_frame: f64,
    pub background: [u8; 3],
    pub selected_groups: Vec<GroupKind>,

    pub authored_scale_flags: bool,
    /// The policy this build ran under, stated so a capture pair is readable.
    pub scale_flags: ScaleFlagPolicy,
    pub unsupported: Vec<Unsupported>,
}

impl MapSceneReport {
    pub fn objects_hidden(&self) -> usize {
        self.hidden_at_spawn + self.hidden_by_script
    }

    pub fn scale_flag_mode(&self) -> ScaleFlagMode {
        match self.scale_flags {
            ScaleFlagPolicy::ForceInherit => ScaleFlagMode::ForceInherit,
            ScaleFlagPolicy::Archive if self.authored_scale_flags => ScaleFlagMode::Authored,
            ScaleFlagPolicy::Archive => ScaleFlagMode::ForceInherit,
        }
    }
}

/// The prepared static scene of one map zone.
#[derive(Debug)]
pub struct MapScene {
    pub map: u32,
    pub zone: u8,
    pub placements: Vec<Placement>,
    pub terrain: Vec<TerrainRecord>,
    pub heights: Vec<HeightGrid>,
    pub schedules: Vec<DaySchedule>,
    pub report: MapSceneReport,
}

/// Decode slots 2, 3 and 5 of a prepared archive and build its static scene.
///
/// Slot 3 is required; a map with none is an error, not an empty scene. Slots 2
/// and 5 are optional: three shipped archives (1202..1204) carry no slot 2 and
/// the loader treats that as "no event scripts".
pub fn prepare_archive(
    archive: &PreparedMapArchive,
    output_limit: usize,
    options: &MapSceneOptions,
) -> io::Result<MapScene> {
    let scene = archive
        .decode_attachment(SCENE_SLOT, output_limit)?
        .ok_or_else(|| invalid("map archive has no slot 3 scene chain"))?;
    let terrain = archive.decode_attachment(TERRAIN_SLOT, output_limit)?;
    let scripts = archive.decode_attachment(SCRIPT_SLOT, output_limit)?;
    prepare(
        &MapSlots {
            map: archive.map,
            scene: &scene,
            terrain: terrain.as_deref(),
            scripts: scripts.as_deref(),
        },
        options,
    )
}

/// The world-clock day schedules of a decoded slot-2 script Kods alone, with
/// the band [`MapSceneOptions::day_frame`] selects already resolved.
///
/// The schedule half of [`prepare`], for a caller that needs the day clock
/// without building a paint list — the map ambient does. Selection, band order
/// and the `round(frame * 43563)` tick recovery are identical, because this is
/// the same pair of walks `prepare` runs. Whatever the script scan could not
/// answer is returned rather than dropped.
pub fn day_schedules(
    scripts: Option<&[u8]>,
    options: &MapSceneOptions,
) -> io::Result<(Vec<DaySchedule>, Vec<Unsupported>)> {
    let mut unsupported = Vec::new();
    let payloads = collect_scripts(scripts, &options.limits, &mut unsupported)?;
    let schedules = collect_schedules(&payloads, options, &options.limits)?;
    Ok((schedules, unsupported))
}

/// Build one zone's static map scene from its decoded slots.
pub fn prepare(slots: &MapSlots<'_>, options: &MapSceneOptions) -> io::Result<MapScene> {
    if options.zone >= ZONE_COUNT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "background zone index is outside background's four records",
        ));
    }
    let limits = options.limits;
    let mut unsupported = Vec::new();
    let segments = chain::segments(slots.scene, limits.segments)?;

    // Step 2 of the engine order: the scene handler is built before the
    // landscape attaches to it, so the placements come first.
    let mut placements = Vec::new();
    let mut handler = Vec::new();

    let scale_flag_mode = match options.scale_flags {
        ScaleFlagPolicy::ForceInherit => ScaleFlagMode::ForceInherit,
        ScaleFlagPolicy::Archive => {
            package_scale_flag_mode(&segments, &limits).unwrap_or(ScaleFlagMode::ForceInherit)
        }
    };
    for (tree_index, segment_index) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
        .map(|(index, _)| index)
        .enumerate()
    {
        let model_index = options
            .model_index_base
            .checked_add(u32::try_from(tree_index).map_err(io::Error::other)?)
            .ok_or_else(|| invalid("map scene model index overflow"))?;
        let placement = place_tree(
            slots.scene,
            &segments,
            segment_index,
            tree_index,
            model_index,
            options,
            scale_flag_mode,
            &mut unsupported,
            &mut handler,
        )?;
        placements.try_reserve(1).map_err(io::Error::other)?;
        placements.push(placement);
    }

    let scripts = collect_scripts(slots.scripts, &limits, &mut unsupported)?;
    apply_script_visibility(
        &segments,
        &scripts,
        options,
        &mut placements,
        &mut unsupported,
    )?;

    // Step 5: the landscape binds to the objects the handler already holds.
    let terrain = prepare_terrain(slots.terrain, &handler, options, &mut unsupported)?;
    let heights = collect_heights(&segments, &limits, &mut unsupported)?;
    let schedules = collect_schedules(&scripts, options, &limits)?;

    let authored_scale_flags = match package_scale_flag_mode(&segments, &limits) {
        Ok(mode) => matches!(mode, ScaleFlagMode::Authored),
        Err(error) => {
            unsupported.try_reserve(1).map_err(io::Error::other)?;
            unsupported.push(Unsupported {
                stage: "scale-flags",
                tree: None,
                node: None,
                reason: format!(
                    "slot 3 opcode-4 walk refused, scene asset handler+0x9E stays clear: {error}"
                ),
            });
            false
        }
    };

    let mut report = MapSceneReport {
        map: slots.map,
        zone: options.zone,
        trees: placements.len(),
        day_frame: options.day_frame,
        background: options.background.rgb,
        selected_groups: options.groups.selected(),
        authored_scale_flags,
        scale_flags: options.scale_flags,
        ..MapSceneReport::default()
    };
    let mut nodes = BTreeSet::new();
    for placement in &placements {
        report.objects_placed += placement.list.len();
        report.hidden_at_spawn += placement.hidden_at_spawn.len();
        report.hidden_by_script += placement.hidden_by_script.len();
        report.zone_nodes += placement.zone_nodes.len();
        report.hidden_by_zone += placement.hidden_by_zone.len();
        report.lights += placement.lights.len();
        report.shadow_lights += placement
            .lights
            .iter()
            .filter(|light| light.record.casts_shadow != 0)
            .count();
        for item in &placement.list.items {
            nodes.insert((placement.tree_index, item.node_index));
        }
    }
    report.nodes_placed = nodes.len();
    report.terrain_groups = terrain.len();
    report.terrain_groups_selected = terrain.iter().filter(|record| record.selected).count();
    report.terrain_triangles = terrain.iter().map(|record| record.triangles).sum();
    report.terrain_attached = terrain
        .iter()
        .filter(|record| record.attachment.is_some())
        .count();
    report.height_grids = heights.len();
    report.height_samples = heights.iter().map(|grid| grid.samples).sum();
    report.schedules = schedules.len();
    report.schedule_bands = schedules.iter().map(|s| s.bands.len()).sum();
    report.selected_band_second = schedules.first().and_then(|schedule| {
        schedule
            .selected_band
            .and_then(|index| schedule.bands.get(index))
            .map(|band| band.second)
    });
    report.unsupported = unsupported;

    Ok(MapScene {
        map: slots.map,
        zone: options.zone,
        placements,
        terrain,
        heights,
        schedules,
        report,
    })
}

#[derive(Debug, Clone, Copy)]
struct HandlerObject<'a> {
    tree_index: usize,
    node_index: u32,
    present: bool,
    name: Option<&'a [u8]>,
}

fn node_local_sphere(
    tree: &ssf::Tree<'_>,
    node_index: usize,
    segments: &[Segment<'_>],
) -> io::Result<Option<([f32; 3], f32)>> {
    let source_index = tree.spf_attachment_source(node_index)?;
    let source = tree
        .nodes
        .get(source_index)
        .ok_or_else(|| invalid("map SPF source node out of range"))?;
    let Some(index) = source.referenced_segment(segments)? else {
        return Ok(None);
    };
    let Some(segment) = segments.get(index) else {
        return Ok(None);
    };
    if segment.magic != *b"FPS\0" {
        return Ok(None);
    }
    let (Ok(centre), Ok(radius)) = (
        fps::bounding_center(segment),
        fps::shadow_probe_y_offset(segment),
    ) else {
        return Ok(None);
    };
    if !centre.iter().all(|value| value.is_finite()) || !radius.is_finite() || radius < 0.0 {
        return Ok(None);
    }
    Ok(Some((centre, radius)))
}

#[allow(clippy::too_many_arguments)]
fn place_tree<'a>(
    package: &[u8],
    segments: &[Segment<'a>],
    segment_index: usize,
    tree_index: usize,
    model_index: u32,
    options: &MapSceneOptions,
    scale_flag_mode: ScaleFlagMode,
    unsupported: &mut Vec<Unsupported>,
    handler: &mut Vec<HandlerObject<'a>>,
) -> io::Result<Placement> {
    let limits = options.limits;
    let segment = segments
        .get(segment_index)
        .ok_or_else(|| invalid("map scene tree index out of range"))?;
    let tree = ssf::parse(segment, limits.nodes, limits.commands)?;
    let hierarchy = tree.hierarchy()?;
    let lod_groups = lod_groups(&tree, segments)?;
    let mut visibility_nodes = Vec::new();
    visibility_nodes
        .try_reserve_exact(tree.nodes.len())
        .map_err(io::Error::other)?;

    let worlds = lycoris_assets::transform::evaluate_tree(
        &tree,
        lycoris_assets::transform::NodeMatrices {
            base: IDENTITY_MATRIX,
            world: IDENTITY_MATRIX,
        },
        scale_flag_mode,
        limits.nodes,
    )
    .unwrap_or_else(|_| vec![None; tree.nodes.len()]);
    for (index, node) in tree.nodes.iter().enumerate() {
        visibility_nodes.push(RuntimeVisibilityNode {
            node_index: u32::try_from(index).map_err(io::Error::other)?,
            parent: hierarchy.parents[index]
                .map(u32::try_from)
                .transpose()
                .map_err(io::Error::other)?,
            name: node.name.map(ToOwned::to_owned),
            class: (node.category(), node.node_type()),

            object_flags: if node.is_mesh() {
                node.object_flags().unwrap_or(0)
            } else {
                0
            },
            world: worlds
                .get(index)
                .and_then(|entry| entry.as_ref())
                .map(|matrices| matrices.world),
            local_sphere: if node.is_mesh() {
                node_local_sphere(&tree, index, segments)?
            } else {
                None
            },
        });
    }
    for (index, node) in tree.nodes.iter().enumerate() {
        handler.try_reserve(1).map_err(io::Error::other)?;
        handler.push(HandlerObject {
            tree_index,
            node_index: u32::try_from(index).map_err(io::Error::other)?,
            present: matches!(node.category(), 0 | 2) && node.name.is_some(),
            name: node.name,
        });
    }

    // Each placement is one tree with its own `model_index`, so the build is
    // addressed at this segment and handed the whole chain: `build_tree` visits
    // only this tree's nodes while every other segment stays reachable at its
    // own package offset.
    let mut build = options.build;
    build.model_index = model_index;
    let prepared = scene::build_tree(package, segments, segment_index, &build)?;
    for diagnostic in &prepared.diagnostics {
        unsupported.try_reserve(1).map_err(io::Error::other)?;
        unsupported.push(Unsupported {
            stage: "scene",
            tree: Some(tree_index),
            node: diagnostic.node_index,
            reason: diagnostic.message.clone(),
        });
    }

    let mut hidden_at_spawn = Vec::new();
    hidden_at_spawn
        .try_reserve_exact(prepared.hidden_at_spawn.len())
        .map_err(io::Error::other)?;
    for (node_index, name) in prepared.hidden_at_spawn {
        hidden_at_spawn.push(HiddenNode { node_index, name });
    }

    let bound = match lights::bind(&tree, segments, limits.lights) {
        Ok(bound) => bound,
        Err(error) => {
            unsupported.try_reserve(1).map_err(io::Error::other)?;
            unsupported.push(Unsupported {
                stage: "lights",
                tree: Some(tree_index),
                node: None,
                reason: format!("authored light binding refused: {error}"),
            });
            Vec::new()
        }
    };
    let mut map_lights = Vec::new();
    map_lights
        .try_reserve_exact(bound.len())
        .map_err(io::Error::other)?;
    for light in bound {
        map_lights.push(MapLight {
            tree_index,
            node_index: u32::try_from(light.node_index).map_err(io::Error::other)?,
            segment_index: light.segment_index,
            name: light.name.and_then(decode_name),
            target_node: light
                .target_node
                .map(u32::try_from)
                .transpose()
                .map_err(io::Error::other)?,
            target_roll_bits: light.target_roll.map(f32::to_bits),
            record: light.record,
        });
    }

    let mut zone_nodes = Vec::new();
    let mut hidden_by_zone = Vec::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        let Some(name) = node.name else { continue };
        if !name.starts_with(lycoris_assets::visibility::ZONE_NAME_PREFIX) {
            continue;
        }
        let node_index = u32::try_from(index).map_err(io::Error::other)?;
        zone_nodes.try_reserve(1).map_err(io::Error::other)?;
        zone_nodes.push(HiddenNode {
            node_index,
            name: decode_name(name),
        });
    }
    let mut list = prepared.list;
    if let ZoneSelection::Zone(zone) = options.zone_selection {
        let mut hide = BTreeSet::new();
        for (index, node) in tree.nodes.iter().enumerate() {
            let Some(name) = node.name else { continue };
            if lycoris_assets::visibility::zone_hides(name, zone) {
                hide.insert(u32::try_from(index).map_err(io::Error::other)?);
            }
        }
        let mut removed = BTreeSet::new();
        for item in &list.items {
            if hide.contains(&item.node_index) {
                removed.insert(item.node_index);
            }
        }
        list.items.retain(|item| !hide.contains(&item.node_index));
        for node_index in removed {
            hidden_by_zone.try_reserve(1).map_err(io::Error::other)?;
            hidden_by_zone.push(HiddenNode {
                node_index,
                name: tree
                    .nodes
                    .get(usize::try_from(node_index).map_err(io::Error::other)?)
                    .and_then(|node| node.name)
                    .and_then(decode_name),
            });
        }
    }

    Ok(Placement {
        model_index,
        tree_index,
        segment_index,
        nodes: tree.nodes.len(),
        list,
        hidden_at_spawn,
        hidden_by_script: Vec::new(),
        visibility_nodes,
        hidden_by_zone,
        zone_nodes,
        lights: map_lights,
        lod_groups,
    })
}

/// One slot-2 script, borrowed, as [`evd::Script::parse_slice`] accepted it.
#[derive(Debug)]
struct ScriptPayload<'a> {
    slot: usize,
    slice: evd::ScriptSlice<'a>,
}

/// Read every EVD member in the slot-2 nested Kods in slot order. Member extents need not be word
/// aligned. Script::parse_slice trims trailing partial words and reports markers beyond the bounded
/// slice without rejecting the whole map.
fn collect_scripts<'a>(
    slot: Option<&'a [u8]>,
    limits: &MapSceneLimits,
    unsupported: &mut Vec<Unsupported>,
) -> io::Result<Vec<ScriptPayload<'a>>> {
    let mut output = Vec::new();
    let Some(bytes) = slot else {
        return Ok(output);
    };
    let archive = match Kods::parse(bytes, 0) {
        Ok(archive) => archive,
        Err(error) => {
            unsupported.try_reserve(1).map_err(io::Error::other)?;
            unsupported.push(Unsupported {
                stage: "scripts",
                tree: None,
                node: None,
                reason: format!("slot 2 is not a Kods of scripts: {error}"),
            });
            return Ok(output);
        }
    };
    if archive.count > limits.scripts {
        return Err(invalid("map script budget exceeded"));
    }
    for slice in archive.internal_slices()? {
        let Some(data) = bytes.get(slice.offset..slice.offset + slice.bytes) else {
            continue;
        };
        if data.len() > limits.script_bytes {
            unsupported.try_reserve(1).map_err(io::Error::other)?;
            unsupported.push(Unsupported {
                stage: "scripts",
                tree: None,
                node: None,
                reason: format!("script {} exceeds the byte budget", slice.slot),
            });
            continue;
        }
        if data.get(..4) != Some(b"EVD\x01") {
            continue;
        }
        let parsed = match evd::Script::parse_slice(data, limits.script_bytes, limits.markers) {
            Ok(parsed) => parsed,
            Err(error) => {
                unsupported.try_reserve(1).map_err(io::Error::other)?;
                unsupported.push(Unsupported {
                    stage: "scripts",
                    tree: None,
                    node: None,
                    reason: format!("script {} refused: {error}", slice.slot),
                });
                continue;
            }
        };
        // Trimming a sub-word tail off a Kods extent is expected padding, not
        // an unsupported feature, and drops no command: every command offset
        // this module walks is word aligned. An out-of-payload marker entry is
        // different — it is the engine reading past its allocation, so it is
        // named. Neither occurs on either shipped release.
        for entry in parsed.outside_payload() {
            unsupported.try_reserve(1).map_err(io::Error::other)?;
            unsupported.push(Unsupported {
                stage: "scripts",
                tree: None,
                node: None,
                reason: format!(
                    "script {} marker {} word {:#010x} addresses byte {:#x}, outside the \
                     {}-byte slice",
                    slice.slot, entry.index, entry.word, entry.offset, parsed.markers.payload_bytes
                ),
            });
        }
        output.try_reserve(1).map_err(io::Error::other)?;
        output.push(ScriptPayload {
            slot: slice.slot,
            slice: parsed,
        });
    }
    Ok(output)
}

#[derive(Debug, Clone)]
struct VisibilityOp {
    name: Vec<u8>,

    value: f32,
    with_children: bool,
}

/// Inspect EVD opcode 0x47 mode 1 in file order. This is an approximation: branches are not
/// evaluated. Mode 2 needs the current object and is skipped; mode 0 addresses the whole
/// background. Runtime execution must use the interpreter.
fn script_visibility(payload: &[u8], limits: &MapSceneLimits) -> io::Result<Vec<VisibilityOp>> {
    let mut output = Vec::new();
    walk_commands(payload, 0x0c, limits.script_commands, |offset, word| {
        let opcode = word as u8;
        let count = usize::from((word >> 8) as u8);
        let argument = (word >> 16) as u8;
        if opcode != BACKGROUND_VISIBILITY || (argument >> 6) & 3 != 1 || count == 0 {
            return Ok(true);
        }
        let start = offset.checked_add(4).ok_or_else(|| invalid("EVD cursor"))?;
        let bytes = payload
            .get(
                start
                    ..start
                        .checked_add(count * 4)
                        .ok_or_else(|| invalid("EVD cursor"))?,
            )
            .ok_or_else(|| invalid("EVD visibility operands out of range"))?;
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes.len());
        let mut name = Vec::new();
        name.try_reserve_exact(end).map_err(io::Error::other)?;
        name.extend_from_slice(&bytes[..end]);
        output.try_reserve(1).map_err(io::Error::other)?;
        output.push(VisibilityOp {
            name,
            value: f32::from(u8::from(argument & 1 == 0)),
            with_children: (argument >> 1) & 1 == 1,
        });
        Ok(true)
    })?;
    Ok(output)
}

/// Apply the chosen script's spawn overrides across every placement.
fn apply_script_visibility(
    segments: &[Segment<'_>],
    scripts: &[ScriptPayload<'_>],
    options: &MapSceneOptions,
    placements: &mut [Placement],
    unsupported: &mut Vec<Unsupported>,
) -> io::Result<()> {
    let wanted = match options.script_visibility {
        ScriptVisibility::Ignore => return Ok(()),
        ScriptVisibility::EntryScript => ENTRY_SCRIPT,
        ScriptVisibility::Script(slot) => slot,
    };
    let Some(script) = scripts.iter().find(|script| script.slot == wanted) else {
        if matches!(options.script_visibility, ScriptVisibility::Script(_)) {
            unsupported.try_reserve(1).map_err(io::Error::other)?;
            unsupported.push(Unsupported {
                stage: "visibility",
                tree: None,
                node: None,
                reason: format!("slot 2 has no script {wanted}"),
            });
        }
        return Ok(());
    };
    let ops = script_visibility(script.slice.payload(), &options.limits)?;
    if ops.is_empty() {
        return Ok(());
    }
    for placement in placements.iter_mut() {
        let segment = segments
            .get(placement.segment_index)
            .ok_or_else(|| invalid("placement segment index out of range"))?;
        let tree = ssf::parse(segment, options.limits.nodes, options.limits.commands)?;
        let hierarchy = tree.hierarchy()?;
        let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (index, parent) in hierarchy.parents.iter().enumerate() {
            if let Some(parent) = parent {
                children.entry(*parent).or_default().push(index);
            }
        }
        // Last writer wins per node, iterated in stream order.
        let mut resolved: BTreeMap<usize, f32> = BTreeMap::new();
        for op in &ops {
            let prefix = op
                .name
                .get(..op.name.len().min(NAME_COMPARE_LIMIT))
                .unwrap_or(&op.name);
            if prefix.is_empty() {
                continue;
            }
            for (index, node) in tree.nodes.iter().enumerate() {
                let Some(name) = node.name else { continue };
                if !name.starts_with(prefix) {
                    continue;
                }
                if op.with_children {
                    for member in subtree(index, &children, tree.nodes.len())? {
                        resolved.insert(member, op.value);
                    }
                } else {
                    resolved.insert(index, op.value);
                }
            }
        }
        let mut hide = BTreeSet::new();
        for (index, value) in resolved {
            let node_index = u32::try_from(index).map_err(io::Error::other)?;
            if value < 0.5 {
                hide.insert(node_index);
            } else if placement
                .hidden_at_spawn
                .iter()
                .any(|hidden| hidden.node_index == node_index)
            {
                unsupported.try_reserve(1).map_err(io::Error::other)?;
                unsupported.push(Unsupported {
                    stage: "visibility",
                    tree: Some(placement.tree_index),
                    node: Some(node_index),
                    reason: "entry script raises a node the file hides at spawn; this build \
                             cannot re-add its records"
                        .into(),
                });
            }
        }
        if hide.is_empty() {
            continue;
        }
        let mut removed = BTreeSet::new();
        for item in &placement.list.items {
            if hide.contains(&item.node_index) {
                removed.insert(item.node_index);
            }
        }
        placement
            .list
            .items
            .retain(|item| !hide.contains(&item.node_index));
        for node_index in removed {
            let name = tree
                .nodes
                .get(usize::try_from(node_index).map_err(io::Error::other)?)
                .and_then(|node| node.name)
                .and_then(decode_name);
            placement
                .hidden_by_script
                .try_reserve(1)
                .map_err(io::Error::other)?;
            placement
                .hidden_by_script
                .push(HiddenNode { node_index, name });
        }
    }
    Ok(())
}

/// The node and every descendant, in ascending index order, bounded by the
/// tree's own size so a malformed parent graph cannot loop.
fn subtree(
    root: usize,
    children: &BTreeMap<usize, Vec<usize>>,
    nodes: usize,
) -> io::Result<Vec<usize>> {
    let mut output = Vec::new();
    let mut stack = vec![root];
    let mut seen = BTreeSet::new();
    while let Some(index) = stack.pop() {
        if !seen.insert(index) {
            continue;
        }
        if seen.len() > nodes {
            return Err(invalid("FSS subtree exceeds the node count"));
        }
        output.try_reserve(1).map_err(io::Error::other)?;
        output.push(index);
        if let Some(list) = children.get(&index) {
            stack.extend_from_slice(list);
        }
    }
    output.sort_unstable();
    Ok(output)
}

fn prepare_terrain(
    slot: Option<&[u8]>,
    handler: &[HandlerObject<'_>],
    options: &MapSceneOptions,
    unsupported: &mut Vec<Unsupported>,
) -> io::Result<Vec<TerrainRecord>> {
    let mut output = Vec::new();
    let Some(bytes) = slot else {
        return Ok(output);
    };
    let landscape = match rlf::parse(bytes, options.limits.groups, options.limits.triangles) {
        Ok(landscape) => landscape,
        Err(error) => {
            unsupported.try_reserve(1).map_err(io::Error::other)?;
            unsupported.push(Unsupported {
                stage: "terrain",
                tree: None,
                node: None,
                reason: format!("slot 5 landscape refused: {error}"),
            });
            return Ok(output);
        }
    };
    let names: Vec<lycoris_assets::landscape::SceneObjectName<'_>> = handler
        .iter()
        .map(|object| lycoris_assets::landscape::SceneObjectName {
            present: object.present,
            name: object.name,
        })
        .collect();
    output
        .try_reserve_exact(landscape.groups.len())
        .map_err(io::Error::other)?;
    for (index, group) in landscape.groups.iter().enumerate() {
        let kind = GroupKind::from_flags(group.flags);
        if kind.is_none() {
            unsupported.try_reserve(1).map_err(io::Error::other)?;
            unsupported.push(Unsupported {
                stage: "terrain",
                tree: None,
                node: None,
                reason: format!(
                    "RLF group {index} kind {} names no AttachSSFObject prefix",
                    group.flags & 7
                ),
            });
        }
        let state = lycoris_assets::landscape::GroupState::from_authored(group)?;
        let attachment = match kind {
            None => None,
            Some(_) => match lycoris_assets::landscape::attachment_update(
                group.flags,
                group.id,
                Some(&names),
                handler.len().max(1),
            )? {
                lycoris_assets::landscape::AttachmentUpdate::Attach {
                    object_index,
                    disabled,
                    visibility,
                } => handler.get(object_index).map(|object| TerrainAttachment {
                    tree_index: object.tree_index,
                    node_index: object.node_index,
                    name: object.name.and_then(decode_name),
                    disabled,
                    visibility,
                }),
                _ => None,
            },
        };
        output.push(TerrainRecord {
            group: index,
            kind,
            id: group.id,
            flags: group.flags,
            triangles: group.triangles.len() / 12,
            edges: group.edges.len() / 4,
            origin: state.origin,
            disabled: group.flags & 0x8000 != 0,
            selected: kind.is_some_and(|kind| options.groups.selects(kind)),
            attachment,
        });
    }
    Ok(output)
}

/// Every `DNAL` grid of the slot-3 chain, in chain order.
fn collect_heights(
    segments: &[Segment<'_>],
    limits: &MapSceneLimits,
    unsupported: &mut Vec<Unsupported>,
) -> io::Result<Vec<HeightGrid>> {
    let mut output = Vec::new();
    for (index, segment) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == dnal::MAGIC)
    {
        match dnal::from_segment(segment, limits.height_samples) {
            Ok(grid) => {
                output.try_reserve(1).map_err(io::Error::other)?;
                output.push(HeightGrid {
                    segment_index: index,
                    stride: grid.stride,
                    rows: grid.rows,
                    samples: grid.sample_count(),
                });
            }
            Err(error) => {
                unsupported.try_reserve(1).map_err(io::Error::other)?;
                unsupported.push(Unsupported {
                    stage: "heights",
                    tree: None,
                    node: None,
                    reason: format!("DNAL segment {index} refused: {error}"),
                });
            }
        }
    }
    Ok(output)
}

/// Every slot-2 script that seeks markers on the world clock, in slot order.
fn collect_schedules(
    scripts: &[ScriptPayload<'_>],
    options: &MapSceneOptions,
    limits: &MapSceneLimits,
) -> io::Result<Vec<DaySchedule>> {
    let mut output = Vec::new();
    for script in scripts {
        let Some(mut schedule) = day_schedule(script, limits)? else {
            continue;
        };
        if schedule.bands.is_empty() {
            continue;
        }
        schedule.selected_band = schedule.band_at_day_frame(options.day_frame);
        output.try_reserve(1).map_err(io::Error::other)?;
        output.push(schedule);
    }
    Ok(output)
}

fn day_schedule(
    script: &ScriptPayload<'_>,
    limits: &MapSceneLimits,
) -> io::Result<Option<DaySchedule>> {
    let payload = script.slice.payload();
    let mut seek = None;
    walk_commands(payload, 0x0c, limits.script_commands, |_, word| {
        if seek.is_none() && word as u8 == SEEK_MARKER && ((word >> 16) as u8) & 7 == CLOCK_SELECTOR
        {
            seek = Some((word >> 16) as u8);
        }
        Ok(seek.is_none())
    })?;
    let Some(argument) = seek else {
        return Ok(None);
    };
    let marker_type = u32::from(argument >> 5);
    let mut bands = Vec::new();
    for entry in script.slice.resolved_markers() {
        if entry.command as u8 != 0xf0 || entry.kind() != marker_type {
            continue;
        }

        let (plays, other_opcodes) = walk_band(payload, entry.resume_offset(), limits)?;
        bands.try_reserve(1).map_err(io::Error::other)?;
        bands.push(DayBand {
            second: (entry.command >> 8) & MARKER_KEY_MASK,
            marker_offset: entry.offset,
            plays,
            other_opcodes,
        });
    }
    bands.sort_by_key(|band| band.second);
    Ok(Some(DaySchedule {
        script: script.slot,
        marker_type,
        advance_if_lower: (argument >> 3) & 1 == 1,
        bands,
        selected_band: None,
    }))
}

/// One band's commands, following unconditional jumps, stopping at the next
/// `seek_marker`, at `end_script`, or on revisiting an offset.
fn walk_band(
    payload: &[u8],
    start: usize,
    limits: &MapSceneLimits,
) -> io::Result<(Vec<String>, BTreeSet<u8>)> {
    let mut plays = Vec::new();
    let mut other = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut cursor = Some(start);
    let mut budget = limits.script_commands;
    while let Some(from) = cursor {
        let mut jumped = None;
        let mut spent = 0usize;
        let allowance = budget;
        walk_commands(payload, from, allowance, |offset, word| {
            if !seen.insert(offset) {
                return Ok(false);
            }
            spent += 1;
            let opcode = word as u8;
            let count = usize::from((word >> 8) as u8);
            let argument = (word >> 16) as u8;
            if opcode == SEEK_MARKER || opcode == END_SCRIPT {
                return Ok(false);
            }
            if opcode == CONDITIONAL_JUMP {
                match branch_target(payload, offset, count)? {
                    Some((target, 0)) => {
                        jumped = Some(target);
                        return Ok(false);
                    }
                    _ => {
                        other.insert(opcode);
                        return Ok(true);
                    }
                }
            }
            if opcode != PLAY_BACKGROUND_ANIMATION || (argument >> 3) & 3 != 1 || count < 5 {
                other.insert(opcode);
                return Ok(true);
            }
            let at = offset.checked_add(8).ok_or_else(|| invalid("EVD cursor"))?;
            let bytes = payload
                .get(at..at.checked_add(16).ok_or_else(|| invalid("EVD cursor"))?)
                .ok_or_else(|| invalid("EVD play name out of range"))?;
            match decode_name(bytes) {
                Some(name) => {
                    plays.try_reserve(1).map_err(io::Error::other)?;
                    plays.push(name);
                }
                None => {
                    other.insert(opcode);
                }
            }
            Ok(true)
        })?;
        budget = budget.saturating_sub(spent);
        cursor = jumped.filter(|target| *target < payload.len() && budget > 0);
    }
    Ok((plays, other))
}

/// `(target offset, condition id)` for an opcode-`0x02` command.
///
/// The first operand word carries the condition id in its top byte and a signed
/// 24-bit **word** displacement below it; the target is `offset + 8 + 4*rel`,
/// eight bytes further when a condition payload follows.
fn branch_target(payload: &[u8], offset: usize, count: usize) -> io::Result<Option<(usize, u8)>> {
    if count < 1 {
        return Ok(None);
    }
    let at = offset.checked_add(4).ok_or_else(|| invalid("EVD cursor"))?;
    let Some(word) = read_u32(payload, at) else {
        return Ok(None);
    };
    let condition = (word >> 24) as u8;
    let mut relative = i64::from(word & 0x00ff_ffff);
    if relative & 0x0080_0000 != 0 {
        relative -= 0x0100_0000;
    }
    let base = i64::try_from(offset).map_err(io::Error::other)? + 8 + i64::from(condition != 0) * 8;
    let target = base + relative * 4;
    Ok(usize::try_from(target)
        .ok()
        .map(|target| (target, condition)))
}

fn walk_commands(
    payload: &[u8],
    start: usize,
    budget: usize,
    mut visit: impl FnMut(usize, u32) -> io::Result<bool>,
) -> io::Result<()> {
    let mut cursor = start;
    for _ in 0..budget {
        let Some(word) = read_u32(payload, cursor) else {
            return Ok(());
        };
        let opcode = word as u8;
        let count = usize::from((word >> 8) as u8);
        let next = if opcode >= 0xf0 {
            cursor.checked_add(4)
        } else {
            cursor
                .checked_add(4)
                .and_then(|at| at.checked_add(count * 4))
        }
        .ok_or_else(|| invalid("EVD cursor overflow"))?;
        if next > payload.len() {
            return Ok(());
        }
        if !visit(cursor, word)? {
            return Ok(());
        }
        if opcode == END_SCRIPT {
            return Ok(());
        }
        cursor = next;
    }
    Ok(())
}

/// A stored 16-byte name, decoded far enough to be printable.
///
/// Names are Shift-JIS. The single-byte half-width katakana range is decoded
/// because shipped map names use it; a double-byte lead yields `None` rather
/// than inviting a guessed transcoding. This is the same policy
/// `crate::scene`'s node names use.
fn decode_name(raw: &[u8]) -> Option<String> {
    let bytes = match raw.iter().position(|byte| *byte == 0) {
        Some(end) => raw.get(..end)?,
        None => raw,
    };
    if bytes.is_empty() {
        return None;
    }
    let mut text = String::new();
    for byte in bytes {
        match byte {
            0x00..=0x7f => text.push(char::from(*byte)),
            0xa1..=0xdf => text.push(char::from_u32(0xff61 + u32::from(*byte - 0xa1))?),
            _ => return None,
        }
    }
    Some(text)
}

fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    let mut value = [0u8; 4];
    value.copy_from_slice(bytes);
    Some(u32::from_le_bytes(value))
}
