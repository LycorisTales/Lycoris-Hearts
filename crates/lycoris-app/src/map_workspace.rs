use crate::map_view::{EnvironmentControls, PreparedMap};
use lycoris_assets::{camera::CameraProjectionState, skin::MatrixRows};
use lycoris_engine::world::{clock::WorldClock, map_object_animation};
use lycoris_formats::{evd, fas, kods::Kods, rlf};
use lycoris_render::view::{DisplayMode, GameCamera, ScreenPlacement};
use std::{collections::BTreeMap, io, sync::Arc};

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

// ------------------------------------------------------------------ the clock

pub const DAY_MINUTES: u32 = 24 * 60;

pub const HOUR_TICKS: i32 = 0x0003_4BC0;
/// Ticks in one in-game minute.
pub const MINUTE_TICKS: i32 = 3600;
/// The clock the Maps workspace opens at, 13:00 — the same default the legacy
/// Python viewer's map workspace uses (`model_viewer.py:3207`,
/// `DEFAULT_CLOCK = "13:00"`), kept so the two can be compared frame for frame.
pub const DEFAULT_CLOCK_MINUTES: u32 = 13 * 60;

/// The world-clock tick count a time of day names.
#[must_use]
pub fn clock_ticks(minutes: u32) -> i32 {
    let minutes = i32::try_from(minutes % DAY_MINUTES).unwrap_or(0);
    (minutes / 60) * HOUR_TICKS + (minutes % 60) * MINUTE_TICKS
}

#[must_use]
pub fn day_frame_of_clock(minutes: u32) -> f64 {
    f64::from(WorldClock::day_frame_of(clock_ticks(minutes)))
}

/// The nearest minute to a `0..120` day frame, for a slider that has to show a
/// frame someone else chose (`--map-day-frame`, a restored setting).
#[must_use]
pub fn clock_minutes_of_day_frame(day_frame: f64) -> u32 {
    if !day_frame.is_finite() {
        return DEFAULT_CLOCK_MINUTES;
    }
    let ticks = (day_frame.rem_euclid(lycoris_render::map_scene::DAY_FRAMES)
        * lycoris_render::map_scene::DAY_FRAME_TICKS)
        .round();
    let minutes = (ticks / f64::from(MINUTE_TICKS)).round();
    (minutes.clamp(0., f64::from(DAY_MINUTES - 1)) as u32) % DAY_MINUTES
}

/// `HH:MM` for the slider's label.
#[must_use]
pub fn clock_text(minutes: u32) -> String {
    let minutes = minutes % DAY_MINUTES;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

// -------------------------------------------------------- the stand positions

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StandPosition {
    pub index: usize,

    pub authored: [f32; 3],
    /// Euler angles in radians, `record × π/2048`.
    pub rotation: [f32; 3],

    pub empty: bool,
}

pub const STAND_ROTATION_SCALE_BITS: u32 = 0x3AC9_0FDB;

pub const DEFAULT_STAND: usize = 1;

/// Decode the whole stand table of one map's slot-5 `RLF2`.
///
/// `Ok(Vec::new())` is a map whose `RLF2+0x0C` is zero — 3 of the 885 US
/// archives — not an error.
pub fn stand_positions(
    terrain: Option<&[u8]>,
    max_groups: usize,
) -> io::Result<Vec<StandPosition>> {
    let Some(bytes) = terrain else {
        return Ok(Vec::new());
    };
    let landscape = rlf::parse(bytes, max_groups, usize::MAX)?;
    let Some(table) = landscape.stand_table else {
        return Ok(Vec::new());
    };
    let count = table
        .get(..4)
        .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]) as usize)
        .ok_or_else(|| other("RLF2 stand table has no count word"))?;
    let records = table
        .get(8..)
        .ok_or_else(|| other("RLF2 stand table has no records"))?;
    if count.saturating_mul(12) > records.len() {
        return Err(other(format!(
            "RLF2 stand table names {count} records and holds {} bytes",
            records.len()
        )));
    }
    let scale = f32::from_bits(STAND_ROTATION_SCALE_BITS);
    let mut output = Vec::new();
    output.try_reserve_exact(count).map_err(other)?;
    for (index, record) in records.as_chunks::<12>().0.iter().take(count).enumerate() {
        let lane = |at: usize| -> i16 { i16::from_le_bytes([record[at], record[at + 1]]) };
        output.push(StandPosition {
            index,
            authored: [f32::from(lane(0)), f32::from(lane(2)), f32::from(lane(4))],
            rotation: [
                f32::from(lane(6)) * scale,
                f32::from(lane(8)) * scale,
                f32::from(lane(10)) * scale,
            ],
            // `lh` then `andi 0x8000`: the sign bit of the first rotation lane.
            empty: lane(6) as u16 & 0x8000 != 0,
        });
    }
    Ok(output)
}

pub fn stand_pose(
    stand: &StandPosition,
    terrain: Option<&[u8]>,
    max_groups: usize,
    max_triangles_per_group: usize,
) -> io::Result<([f32; 3], bool)> {
    let Some(bytes) = terrain else {
        return Ok((stand.authored, false));
    };
    let landscape = rlf::parse(bytes, max_groups, usize::MAX)?;
    let mut states = Vec::new();
    states
        .try_reserve_exact(landscape.groups.len())
        .map_err(other)?;
    for group in &landscape.groups {
        states.push(lycoris_assets::landscape::GroupState::from_authored(group)?);
    }
    let result = lycoris_assets::landscape::query_background(
        Some(&landscape),
        &mut states,
        lycoris_assets::landscape::BackgroundQuery {
            point: stand.authored,
            top_parent_y: None,
            enabled: true,
            max_triangles_per_group,
        },
        |_, _| Ok(()),
    )?;
    Ok((
        [stand.authored[0], result.height, stand.authored[2]],
        result.cache_update.is_some(),
    ))
}

// ------------------------------------------------------------- the entry camera

/// Which rule produced the map's entry camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryCameraSource {
    RailRest,
    /// No rail camera in the archive: the shot is framed on the stand pose
    /// from `SetDefaultCameraPara`'s 40-degree lens. A **named stand-in**, not
    /// an engine rule — see [`STAND_FRAME_REASON`].
    StandFrame,
}

impl EntryCameraSource {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::RailRest => "RailCam01 authored rest pose",
            Self::StandFrame => "framed on the stand position (stand-in)",
        }
    }
}

/// Why the stand-frame arm is a stand-in, stated wherever it is used.
pub const STAND_FRAME_REASON: &str = "rail camera total control process chooses the field shot from the player's position through calcu frame and get near cp; neither is transcribed, so a map with no RailCam node is framed on the stand pose the engine places the player at rather than on a rail this port cannot solve";

/// The map's entry camera: where the game's own field camera looks from when
/// this map is entered, as far as the transcribed rules reach.
#[derive(Debug, Clone)]
pub struct EntryCamera {
    pub source: EntryCameraSource,
    /// The authored-camera index when [`EntryCameraSource::RailRest`] produced
    /// it, so the UI can select the same preset.
    pub authored_index: Option<usize>,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub projection: CameraProjectionState,
    /// The stand record the field player enters at, when the map has one.
    pub stand: Option<StandPosition>,

    pub stand_pose: Option<[f32; 3]>,
    pub notes: Vec<String>,
}

/// The distance the stand-frame arm pulls back by, as a fraction of the
/// prepared scene's extent. Part of [`STAND_FRAME_REASON`]'s stand-in and
/// nothing the engine states.
const STAND_FRAME_PULLBACK: f32 = 0.55;
/// The height the stand-frame arm lifts the eye to above the stand pose, in the
/// same units and for the same reason.
const STAND_FRAME_LIFT: f32 = 120.0;

const STAND_FRAME_AIM: f32 = 60.0;

/// Resolve the entry camera for one prepared map.
///
/// `extent` is the prepared scene's own radius; it is used only by the
/// stand-frame arm, and only for the pull-back distance the rail would
/// otherwise have supplied.
pub fn entry_camera(
    prepared: &PreparedMap,
    display: DisplayMode,
    extent: f32,
    max_groups: usize,
    max_triangles_per_group: usize,
) -> io::Result<EntryCamera> {
    let mut notes = Vec::new();
    let stands = match stand_positions(prepared.terrain_data.as_deref(), max_groups) {
        Ok(stands) => stands,
        Err(error) => {
            notes.try_reserve(1).map_err(other)?;
            notes.push(format!(
                "stand table: {error}; get stand position has nothing to answer from"
            ));
            Vec::new()
        }
    };
    let stand = stands
        .get(DEFAULT_STAND)
        .filter(|stand| !stand.empty)
        .copied();
    let stand_pose = match &stand {
        Some(stand) => match stand_pose(
            stand,
            prepared.terrain_data.as_deref(),
            max_groups,
            max_triangles_per_group,
        ) {
            Ok((pose, snapped)) => {
                notes.try_reserve(1).map_err(other)?;
                notes.push(format!(
                    "stand {} at {:?}, heading {:.2} deg; Y {} by get height (setting map)",
                    stand.index,
                    pose,
                    stand.rotation[1].to_degrees(),
                    if snapped {
                        "snapped"
                    } else {
                        "kept: no readable terrain"
                    }
                ));
                Some(pose)
            }
            Err(error) => {
                notes.try_reserve(1).map_err(other)?;
                notes.push(format!("stand height query refused: {error}"));
                Some(stand.authored)
            }
        },
        None => {
            notes.try_reserve(1).map_err(other)?;
            notes.push(format!(
                "no usable stand {DEFAULT_STAND} in this map's RLF2 table ({} record(s)); setting map would fall back to the saved [cfg+0x810] vectors",
                stands.len()
            ));
            None
        }
    };

    let rail = prepared.cameras.iter().find(|camera| {
        camera
            .name
            .as_deref()
            .is_some_and(|name| name.starts_with("RailCam"))
    });
    if let Some(camera) = rail {
        let mut projection = camera.projection;
        lycoris_render::view::apply_system_zoom(&mut projection, display, 1.0)?;
        notes.try_reserve(1).map_err(other)?;
        notes.push(format!(
            "rail camera {} taken at its authored rest pose: calcu frame and get near cp are not ported, so the rail is not advanced to the stand position",
            camera.name.as_deref().unwrap_or("RailCam")
        ));
        return Ok(EntryCamera {
            source: EntryCameraSource::RailRest,
            authored_index: Some(camera.index),
            eye: translation(&camera.world),
            target: forward_point(&camera.world),
            projection,
            stand,
            stand_pose,
            notes,
        });
    }

    let pose = stand_pose.unwrap_or([0.; 3]);
    // `sin`/`cos` of the record's Y angle: the direction the player faces. The
    // eye is placed behind that heading, which is the stand-in.
    let (sin, cos) = stand.map_or((0., 1.), |stand| {
        (stand.rotation[1].sin(), stand.rotation[1].cos())
    });
    let back = (extent * STAND_FRAME_PULLBACK).max(200.0);
    let mut projection = CameraProjectionState::background_defaults(640, 448);
    lycoris_render::view::apply_system_zoom(&mut projection, display, 1.0)?;
    notes.try_reserve(1).map_err(other)?;
    notes.push(STAND_FRAME_REASON.to_owned());
    Ok(EntryCamera {
        source: EntryCameraSource::StandFrame,
        authored_index: None,
        eye: [
            pose[0] - sin * back,
            pose[1] - STAND_FRAME_LIFT,
            pose[2] - cos * back,
        ],
        target: [pose[0], pose[1] - STAND_FRAME_AIM, pose[2]],
        projection,
        stand,
        stand_pose,
        notes,
    })
}

pub fn look_at(eye: [f32; 3], target: [f32; 3]) -> io::Result<MatrixRows> {
    let mut matrices = lycoris_assets::transform::NodeMatrices {
        base: IDENTITY,
        world: [
            [1., 0., 0., eye[0]],
            [0., 1., 0., eye[1]],
            [0., 0., 1., eye[2]],
            [0., 0., 0., 1.],
        ],
    };
    lycoris_assets::camera::apply_target_world(&mut matrices, target, 0.)?;
    Ok(matrices.world)
}

const IDENTITY: MatrixRows = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

fn translation(world: &MatrixRows) -> [f32; 3] {
    [world[0][3], world[1][3], world[2][3]]
}

/// A point one unit down the matrix's own `+Z`, which is the direction
/// `GameCamera` looks along.
fn forward_point(world: &MatrixRows) -> [f32; 3] {
    [
        world[0][3] + world[0][2],
        world[1][3] + world[1][2],
        world[2][3] + world[2][2],
    ]
}

/// The [`GameCamera`] an [`EntryCamera`] names.
pub fn entry_game_camera(entry: &EntryCamera) -> io::Result<GameCamera> {
    let world = look_at(entry.eye, entry.target)?;
    GameCamera::new(&entry.projection, ScreenPlacement::default(), &world)
}

// ------------------------------------------------- the map's own script plays

/// Where one resolved play came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaySource {
    /// The unconditional body of the map's own mode-3 script 0, before its
    /// first `seek_marker`.
    EntryScript,
    /// The world-clock band the selected day frame lands in.
    DayBand,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScriptPlay {
    pub source: PlaySource,
    pub offset: usize,
    pub name: [u8; 16],
    pub flags: u16,
    pub loops: u16,
    pub start: f32,
    pub end: f32,
    pub speed: f32,
}

impl ScriptPlay {
    #[must_use]
    pub fn name_text(&self) -> String {
        let end = self.name.iter().position(|b| *b == 0).unwrap_or(16);
        String::from_utf8_lossy(&self.name[..end]).into_owned()
    }
}

/// EVD opcodes this walk recognises.
const PLAY_BACKGROUND_ANIMATION: u8 = 0x45;
const SEEK_MARKER: u8 = 0x0d;
const CONDITIONAL_JUMP: u8 = 0x02;
const END_SCRIPT: u8 = 0xff;

const CLOCK_SELECTOR: u8 = 3;
/// The marker key mask `resolved_markers` reports the band second under.
const MARKER_KEY_MASK: u32 = 0x000f_ffff;

pub fn script_plays(
    scripts: Option<&[u8]>,
    day_frame: f64,
    limits: PlayScanLimits,
) -> io::Result<(Vec<ScriptPlay>, Vec<String>)> {
    let mut plays = Vec::new();
    let mut notes = Vec::new();
    let Some(bytes) = scripts else {
        return Ok((plays, notes));
    };
    let archive = match Kods::parse(bytes, 0) {
        Ok(archive) => archive,
        Err(error) => {
            notes.push(format!("slot 2 is not a Kods of scripts: {error}"));
            return Ok((plays, notes));
        }
    };
    for slice in archive.internal_slices()? {
        let Some(data) = bytes.get(slice.offset..slice.offset.saturating_add(slice.bytes)) else {
            continue;
        };
        if data.get(..4) != Some(b"EVD\x01") || data.len() > limits.script_bytes {
            continue;
        }
        let script = match evd::Script::parse_slice(data, limits.script_bytes, limits.markers) {
            Ok(script) => script,
            Err(error) => {
                notes.push(format!(
                    "map script {} could not be decoded: {error}",
                    slice.slot
                ));
                continue;
            }
        };
        if slice.slot == 0 {
            let (body, refused) = walk_plays(
                &script,
                evd::ENTRY_OFFSET,
                PlaySource::EntryScript,
                limits.commands,
            )?;
            plays.extend(body);
            notes.extend(refused);
        }
        let (band, refused) = day_band_plays(&script, day_frame, limits)?;
        plays.extend(band);
        notes.extend(refused);
    }
    Ok((plays, notes))
}

/// Budgets for [`script_plays`], the same shape `map_scene::MapSceneLimits` has.
#[derive(Debug, Clone, Copy)]
pub struct PlayScanLimits {
    pub script_bytes: usize,
    pub markers: usize,
    pub commands: usize,
}

impl Default for PlayScanLimits {
    fn default() -> Self {
        Self {
            script_bytes: 1 << 20,
            markers: 4096,
            commands: 65536,
        }
    }
}

/// The plays of the world-clock band the day frame selects, when this script
/// seeks markers on the world clock at all.
fn day_band_plays(
    script: &evd::ScriptSlice<'_>,
    day_frame: f64,
    limits: PlayScanLimits,
) -> io::Result<(Vec<ScriptPlay>, Vec<String>)> {
    let payload = script.payload();

    let mut seek = None;
    let mut offset = evd::ENTRY_OFFSET;
    let mut budget = limits.commands;
    while offset < payload.len() && budget > 0 && seek.is_none() {
        budget -= 1;
        let Ok(instruction) = script.script.instruction(offset) else {
            break;
        };
        if instruction.opcode() == SEEK_MARKER && instruction.argument() & 7 == CLOCK_SELECTOR {
            seek = Some(instruction.argument());
        }
        let next = instruction.next_offset();
        if next <= offset {
            break;
        }
        offset = next;
    }
    let Some(argument) = seek else {
        return Ok((Vec::new(), Vec::new()));
    };
    let marker_type = u32::from(argument >> 5);
    // `DaySchedule::band_at_day_frame`'s own inverse: the engine divides a
    // whole tick count, so the key second is recovered exactly.
    let second = (day_frame.rem_euclid(lycoris_render::map_scene::DAY_FRAMES)
        * lycoris_render::map_scene::DAY_FRAME_TICKS)
        .round()
        / 60.0;
    let mut bands: Vec<(u32, usize)> = Vec::new();
    for entry in script.resolved_markers() {
        if entry.command as u8 != 0xf0 || entry.kind() != marker_type {
            continue;
        }
        bands.try_reserve(1).map_err(other)?;
        bands.push((
            (entry.command >> 8) & MARKER_KEY_MASK,
            entry.resume_offset(),
        ));
    }
    bands.sort_unstable();
    let Some((_, resume)) = bands
        .iter()
        .rev()
        .find(|(key, _)| f64::from(*key) <= second)
        .copied()
    else {
        return Ok((Vec::new(), Vec::new()));
    };
    walk_plays(script, resume, PlaySource::DayBand, limits.commands)
}

fn walk_plays(
    script: &evd::ScriptSlice<'_>,
    start: usize,
    source: PlaySource,
    commands: usize,
) -> io::Result<(Vec<ScriptPlay>, Vec<String>)> {
    let payload = script.payload();
    let mut plays = Vec::new();
    let mut notes = Vec::new();
    let mut seen: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    let mut cursor = Some(start);
    let mut budget = commands;
    while let Some(mut offset) = cursor {
        cursor = None;
        while offset < payload.len() && budget > 0 {
            if !seen.insert(offset) {
                break;
            }
            budget -= 1;
            let Ok(instruction) = script.script.instruction(offset) else {
                break;
            };
            let Ok(command) =
                lycoris_engine::commands::DecodedCommand::from_instruction(&instruction)
            else {
                break;
            };
            if command.opcode == SEEK_MARKER || command.opcode == END_SCRIPT {
                break;
            }
            if command.opcode == CONDITIONAL_JUMP {
                // The first operand's top byte is the condition id and its low
                // 24 bits a signed **word** displacement; only the
                // unconditional arm (id 0) is followed, exactly as
                // `map_scene`'s own band walk does.
                if let Some(word) = command.operands.first()
                    && (word >> 24) as u8 == 0
                {
                    let relative = ((word << 8) as i32) >> 8;
                    let target = (offset as i64) + 8 + i64::from(relative) * 4;
                    if let Ok(target) = usize::try_from(target)
                        && target < payload.len()
                    {
                        cursor = Some(target);
                    }
                    break;
                }
            }
            if command.opcode == PLAY_BACKGROUND_ANIMATION {
                match decode_play(&command, source) {
                    Ok(Some(play)) => {
                        plays.try_reserve(1).map_err(other)?;
                        plays.push(play);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        notes.try_reserve(1).map_err(other)?;
                        notes.push(format!(
                            "opcode 0x45 at {offset:#x} could not be decoded ({error}); the play is reported and not replayed"
                        ));
                    }
                }
            }
            let next = command.ordinary_next();
            if next <= offset {
                break;
            }
            offset = next;
        }
    }
    Ok((plays, notes))
}

fn decode_play(
    command: &lycoris_engine::commands::DecodedCommand,
    source: PlaySource,
) -> io::Result<Option<ScriptPlay>> {
    if (command.argument >> 3) & 3 != 1 {
        return Ok(None);
    }
    let flags = *command
        .operands
        .first()
        .ok_or_else(|| other("opcode 0x45 flags missing"))?;
    let mut next = 1usize;
    let mut name = [0u8; 16];
    for chunk in name.as_chunks_mut::<4>().0 {
        let word = command
            .operands
            .get(next)
            .ok_or_else(|| other("opcode 0x45 inline name truncated"))?;
        *chunk = word.to_le_bytes();
        next += 1;
    }
    let mut scalar = |take: bool, default: f32| -> io::Result<f32> {
        if !take {
            return Ok(default);
        }
        let word = command
            .operands
            .get(next)
            .ok_or_else(|| other("opcode 0x45 float operand truncated"))?;
        next += 1;
        Ok(f32::from_bits(*word))
    };
    let start = scalar(command.argument & 1 != 0, 0.)?;
    let end = scalar(command.argument & 2 != 0, 0.)?;
    let speed = scalar(command.argument & 4 != 0, 1.)?;
    Ok(Some(ScriptPlay {
        source,
        offset: command.offset,
        name,
        flags: flags as u16,
        loops: (flags >> 16) as u16,
        start,
        end,
        speed,
    }))
}

// ------------------------------------------------------- the animation clocks

#[derive(Debug, Default)]
pub struct MapAnimation {
    pub ticks: u32,
    /// Whether the viewer advances the counter each redraw.
    pub playing: bool,
    plays: Vec<ScriptPlay>,
    pack: Option<Arc<map_object_animation::Pack>>,
    state: map_object_animation::State,
    resolved: Option<u32>,
    settle: u32,
    notes: Vec<String>,
}

/// The largest counter the Maps workspace will replay in one step. A viewer
/// that is dragged to a far frame replays from entry, and the engine's own
/// per-entry advance is a handful of floats, so this is a responsiveness bound
/// and not an engine one.
pub const MAX_REPLAY_TICKS: u32 = 60 * 60 * 30;

impl MapAnimation {
    pub fn attach(
        &mut self,
        prepared: &PreparedMap,
        controls: EnvironmentControls,
        limits: PlayScanLimits,
    ) {
        self.notes.clear();
        self.pack = match lycoris_session_assets::map_object_animation::decode(
            prepared.map,
            &prepared.scene,
            prepared.animation.as_deref(),
        ) {
            Ok(pack) => pack.map(Arc::new),
            Err(error) => {
                self.notes.push(format!(
                    "map {}: play animation sub1 metadata could not be decoded ({error}); no named play is replayed",
                    prepared.map
                ));
                None
            }
        };
        match script_plays(prepared.scripts.as_deref(), controls.day_frame, limits) {
            Ok((plays, notes)) => {
                self.plays = plays;
                self.notes.extend(notes);
            }
            Err(error) => {
                self.plays.clear();
                self.notes.push(format!(
                    "the map's own mode-3 script 0 could not be walked for opcode 0x45 ({error})"
                ));
            }
        }
        self.resolved = None;
        self.settle = self.measure_settle();
    }

    #[must_use]
    pub fn settle_ticks(&self) -> u32 {
        self.settle
    }

    fn measure_settle(&mut self) -> u32 {
        let Some(pack) = self.pack.clone() else {
            return 0;
        };
        let mut state = map_object_animation::State::default();
        state.attach(pack);
        for play in &self.plays {
            let _ = state.play(
                &play.name, play.flags, play.start, play.end, play.speed, play.loops,
            );
        }
        let mut settle = 0u32;
        for entry in state.entries.iter().flatten() {
            if entry.speed <= 0.0 {
                continue;
            }
            let laps = ((entry.end - entry.frame) / entry.speed).ceil();
            if !laps.is_finite() || laps <= 0.0 {
                continue;
            }

            settle = settle.max((laps as u32).min(MAX_REPLAY_TICKS));
        }
        settle
    }

    #[must_use]
    pub fn counter(&self) -> f32 {
        self.ticks as f32
    }

    #[must_use]
    pub fn evaluated_frame(&self) -> Option<f32> {
        self.ticks.checked_sub(1).map(|frame| frame as f32)
    }

    /// The plays the script issued, for the inspector.
    #[must_use]
    pub fn plays(&self) -> &[ScriptPlay] {
        &self.plays
    }

    /// Anything the scan or the metadata decode could not answer.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    #[must_use]
    pub fn frames(&self) -> &[map_object_animation::Frame] {
        &self.state.frames
    }

    pub fn resolve(&mut self) {
        if self.resolved == Some(self.ticks) {
            return;
        }
        self.state.clear();
        self.resolved = Some(self.ticks);
        let Some(pack) = self.pack.clone() else {
            return;
        };
        self.state.attach(pack);
        for play in &self.plays {
            if let Err(error) = self.state.play(
                &play.name, play.flags, play.start, play.end, play.speed, play.loops,
            ) && !self
                .notes
                .iter()
                .any(|note| note.contains(&error.to_string()))
            {
                self.notes
                    .push(format!("play {} refused: {error}", play.name_text()));
            }
        }

        for _ in 0..self.ticks.min(MAX_REPLAY_TICKS) {
            self.state.run(1.0, true);
        }
    }
}

// -------------------------------------------------------------- the facing gate

#[must_use]
pub fn facing_hidden_nodes(
    prepared: &PreparedMap,
    camera: Option<&GameCamera>,
) -> (Vec<(usize, u32)>, Vec<String>) {
    let mut hidden = Vec::new();
    let mut refusals = Vec::new();
    let Some(camera) = camera else {
        return (hidden, refusals);
    };

    let planes = camera.frustum_planes().ok();
    if planes.is_none() {
        refusals.push(
            "view frustum culling: the frustum planes could not be built for this camera, so the sphere half did not run and every node stays drawn"
                .to_owned(),
        );
    }
    for placement in &prepared.placements {
        let live = prepared
            .pose
            .as_ref()
            .filter(|pose| pose.tree_index == placement.tree_index)
            .map_or_else(Default::default, |pose| {
                lycoris_render::object_cull::LiveWorlds::new(&pose.matrices)
            });
        let (culled, refused) = match planes.as_ref() {
            Some(planes) => lycoris_render::object_cull::culled_nodes(
                camera.view(),
                planes,
                &placement.visibility_nodes,
                live,
            ),
            None => lycoris_render::object_cull::facing_culled_nodes(
                camera.view(),
                &placement.visibility_nodes,
                live,
            ),
        };
        for node in culled {
            hidden.push((placement.tree_index, node));
        }
        for (node, reason) in refused {
            refusals.push(format!(
                "view frustum culling: tree {} node {node} refused ({reason}); it stays drawn",
                placement.tree_index
            ));
        }

        let eligible = placement
            .visibility_nodes
            .iter()
            .filter(|node| node.world.is_some() && node.local_sphere.is_some())
            .count();
        if planes.is_some() && eligible == 0 && !placement.visibility_nodes.is_empty() {
            refusals.push(format!(
                "view frustum culling: tree {} has no node with both an evaluated object+0x90 and an FPS bounding sphere, so the sphere half examined none of its {} node(s)",
                placement.tree_index,
                placement.visibility_nodes.len()
            ));
        }
    }
    hidden.sort_unstable();
    hidden.dedup();
    (hidden, refusals)
}

/// One line stating what the gate did, for the capture report and the shell.
#[must_use]
pub fn facing_note(hidden: &[(usize, u32)]) -> String {
    format!(
        "view frustum culling: {} node(s) carry object+0x6C bit 4 at this camera — the facing gate (bit 1) or the bounding-sphere reject — so make painting list sub's andi 0x59 does not submit them ({hidden:?}, as (tree, node))",
        hidden.len()
    )
}

// ---------------------------------------------------------------- the node tree

/// Why a node is not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HiddenBy {
    /// The FSS node's own authored visibility.
    pub authored: bool,

    pub script: bool,

    pub zone: bool,

    pub facing: bool,
    /// The viewer's own tick box.
    pub operator: bool,
}

impl HiddenBy {
    #[must_use]
    pub fn any(self) -> bool {
        self.authored || self.script || self.zone || self.facing || self.operator
    }
    #[must_use]
    pub fn label(self) -> String {
        let mut reasons: Vec<&str> = Vec::new();
        if self.authored {
            reasons.push("authored");
        }
        if self.script {
            reasons.push("script 0x47");
        }
        if self.zone {
            reasons.push("zone");
        }
        if self.facing {
            reasons.push("facing gate");
        }
        if self.operator {
            reasons.push("hidden here");
        }
        reasons.join(" · ")
    }
}

/// One row of the Maps inspector's node tree.
#[derive(Debug, Clone)]
pub struct NodeRow {
    pub tree_index: usize,
    pub node_index: u32,
    pub parent: Option<u32>,
    pub name: Option<String>,

    pub category: u8,
    pub node_type: u8,

    pub object_flags: u16,

    pub channels: usize,

    pub halted: bool,
    pub hidden: HiddenBy,
}

impl NodeRow {
    #[must_use]
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => name.clone(),
            None => format!("node {}", self.node_index),
        }
    }
    /// The inspector's one-line detail: what this node is and what moves it.
    #[must_use]
    pub fn detail(&self) -> String {
        let clock = if self.channels == 0 {
            "no channel".to_owned()
        } else if self.halted {
            format!(
                "{} channel(s), halted by SettingMap: only a named play moves it",
                self.channels
            )
        } else {
            format!("{} channel(s) on CBackGround+0x718", self.channels)
        };
        let mut detail = format!(
            "category {} type {} · flags {:#06x} · {clock}",
            self.category, self.node_type, self.object_flags
        );
        if self.hidden.any() {
            detail.push_str(" · hidden: ");
            detail.push_str(&self.hidden.label());
        }
        detail
    }
}

/// The Maps inspector's node tree and the operator's own overrides.
#[derive(Debug, Default)]
pub struct NodeTree {
    rows: Vec<NodeRow>,
    /// `(tree, node)` the operator has hidden by hand. Kept separate from the
    /// engine's own hides so a rebuild never silently adopts one as the other.
    overrides: BTreeMap<(usize, u32), bool>,
    notes: Vec<String>,
}

impl NodeTree {
    #[must_use]
    pub fn rows(&self) -> &[NodeRow] {
        &self.rows
    }
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    /// True when the operator has hidden this node by hand.
    #[must_use]
    pub fn operator_hidden(&self, tree: usize, node: u32) -> bool {
        self.overrides.get(&(tree, node)).copied().unwrap_or(false)
    }
    /// Show or hide one node, and every node beneath it — the legacy viewer's
    /// own rule (`model_viewer.py:5856`, the state propagates down the subtree).
    pub fn set_visible(&mut self, tree: usize, node: u32, visible: bool) {
        let subtree = self.subtree(tree, node);
        for index in subtree {
            self.overrides.insert((tree, index), !visible);
        }
        self.refresh_overrides();
    }
    /// Every operator hide, as the submission's `hidden_nodes` wants them.
    #[must_use]
    pub fn operator_hidden_nodes(&self) -> Vec<(usize, u32)> {
        self.overrides
            .iter()
            .filter(|(_, hidden)| **hidden)
            .map(|(key, _)| *key)
            .collect()
    }
    /// Clear every operator hide.
    pub fn show_all(&mut self) {
        self.overrides.clear();
        self.refresh_overrides();
    }
    /// Hide everything but this node's own subtree.
    pub fn isolate(&mut self, tree: usize, node: u32) {
        let keep: Vec<u32> = self.subtree(tree, node);
        self.overrides.clear();
        for row in &self.rows {
            let inside = row.tree_index == tree && keep.contains(&row.node_index);
            self.overrides
                .insert((row.tree_index, row.node_index), !inside);
        }
        self.refresh_overrides();
    }
    /// Invert every operator hide.
    pub fn invert(&mut self) {
        let rows: Vec<(usize, u32)> = self
            .rows
            .iter()
            .map(|row| (row.tree_index, row.node_index))
            .collect();
        for key in rows {
            let hidden = self.overrides.get(&key).copied().unwrap_or(false);
            self.overrides.insert(key, !hidden);
        }
        self.refresh_overrides();
    }

    fn subtree(&self, tree: usize, root: u32) -> Vec<u32> {
        let mut wanted = vec![root];
        // The rows are in node order and a child's index always exceeds its
        // parent's in an `FSS` tree, so one forward pass closes the set.
        for row in &self.rows {
            if row.tree_index != tree {
                continue;
            }
            if let Some(parent) = row.parent
                && parent != row.node_index
                && wanted.contains(&parent)
                && !wanted.contains(&row.node_index)
            {
                wanted.push(row.node_index);
            }
        }
        wanted
    }

    fn refresh_overrides(&mut self) {
        for row in &mut self.rows {
            row.hidden.operator = self
                .overrides
                .get(&(row.tree_index, row.node_index))
                .copied()
                .unwrap_or(false);
        }
    }

    /// Rebuild the rows for one prepared map, keeping the operator's own hides
    /// for nodes that still exist.
    pub fn rebuild(&mut self, prepared: &PreparedMap, facing: &[(usize, u32)], limit: usize) {
        self.rows.clear();
        self.notes.clear();
        let channels = match channel_census(prepared.animation.as_deref(), limit) {
            Ok(channels) => channels,
            Err(error) => {
                self.notes.push(format!(
                    "slot 4 could not be read for the node tree's channel counts ({error})"
                ));
                BTreeMap::new()
            }
        };
        let types = match node_classes(&prepared.scene, limit) {
            Ok(types) => types,
            Err(error) => {
                self.notes.push(format!(
                    "slot 3 could not be walked for the node tree's classes ({error})"
                ));
                BTreeMap::new()
            }
        };
        for placement in &prepared.placements {
            let script: Vec<u32> = placement.hidden_by_script_nodes.clone();
            let authored: Vec<u32> = placement
                .hidden_at_spawn_named
                .iter()
                .map(|(node, _)| *node)
                .collect();
            let zone: Vec<u32> = placement
                .hidden_by_zone_named
                .iter()
                .map(|(node, _)| *node)
                .collect();
            for node in &placement.visibility_nodes {
                let name = node
                    .name
                    .as_deref()
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
                let count = name
                    .as_deref()
                    .and_then(|name| channels.get(name).copied())
                    .unwrap_or(0);
                let (category, node_type) = types
                    .get(&(placement.tree_index, node.node_index))
                    .copied()
                    .unwrap_or((0, 0));
                self.rows.push(NodeRow {
                    tree_index: placement.tree_index,
                    node_index: node.node_index,
                    parent: node.parent,
                    halted: name.as_deref().is_some_and(|name| {
                        lycoris_render::map_pose::MapTrackClock::for_name(name)
                            == lycoris_render::map_pose::MapTrackClock::Halted
                    }),
                    name,
                    category,
                    node_type,
                    object_flags: node.object_flags,
                    channels: count,
                    hidden: HiddenBy {
                        authored: authored.contains(&node.node_index),
                        script: script.contains(&node.node_index),
                        zone: zone.contains(&node.node_index),
                        facing: facing.contains(&(placement.tree_index, node.node_index)),
                        operator: false,
                    },
                });
            }
        }
        // An override for a node this map does not have is dropped rather than
        // carried into a submission that would never match it.
        let live: Vec<(usize, u32)> = self
            .rows
            .iter()
            .map(|row| (row.tree_index, row.node_index))
            .collect();
        self.overrides.retain(|key, _| live.contains(key));
        self.refresh_overrides();
    }
}

/// How many slot-4 channels each track name carries.
fn channel_census(animation: Option<&[u8]>, limit: usize) -> io::Result<BTreeMap<String, usize>> {
    let mut census = BTreeMap::new();
    let Some(bytes) = animation else {
        return Ok(census);
    };
    let Some(parsed) = fas::parse(bytes, limit, fas::Limits::default())? else {
        return Ok(census);
    };
    for track in &parsed.tracks {
        let name = String::from_utf8_lossy(track.name_bytes()).into_owned();
        *census.entry(name).or_insert(0) += track.channels.len();
    }
    Ok(census)
}

fn node_classes(scene: &[u8], limit: usize) -> io::Result<BTreeMap<(usize, u32), (u8, u8)>> {
    let mut classes = BTreeMap::new();
    let segments = lycoris_formats::chain::segments(scene, limit)?;
    let mut tree_index = 0usize;
    for segment in &segments {
        if segment.magic != *b"FSS\0" {
            continue;
        }
        let tree = lycoris_formats::ssf::parse(segment, limit, limit)?;
        for (index, node) in tree.nodes.iter().enumerate() {
            let Ok(index) = u32::try_from(index) else {
                break;
            };
            classes.insert((tree_index, index), (node.category(), node.node_type()));
        }
        tree_index += 1;
    }
    Ok(classes)
}

#[cfg(test)]
#[path = "../tests/unit/map_workspace/tests.rs"]
mod tests;
