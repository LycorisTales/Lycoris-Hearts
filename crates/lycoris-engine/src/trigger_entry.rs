/// Where a table row's stand number came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum StandSource {
    RbadEntrance,

    #[default]
    Default,
}

impl StandSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RbadEntrance => "rbad_entrance",
            Self::Default => "default",
        }
    }
}

/// Which mechanism arms the map script that launches the event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TriggerKind {
    Init,
    /// Scripts 100-199, the contact scripts the field arms; each polls a
    /// collision attribute or the talk button and launches the event.
    Contact,

    Local,
}

/// The external field mechanism that can start an event directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum EntrySource {
    /// One of the displayed map's own scripts launches the event.
    #[default]
    MapTrigger,
    /// An NPC act/list script launches the event; its map was not recovered.
    Npc,
    /// Both independently observed launch paths exist.
    MapTriggerAndNpc,
    /// No retained field origin names a map, but the event's flag-8000 tester
    /// block authors one. This is an explicit preview fallback.
    AuthoredPreview,
    /// The debug room directly launches this script on map 994. This source is
    /// valid for debug preview only and never enters a retail candidate set.
    DebugPreview,
}

impl EntrySource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MapTrigger => "map_trigger",
            Self::Npc => "npc",
            Self::MapTriggerAndNpc => "map_trigger+npc",
            Self::AuthoredPreview => "authored_preview",
            Self::DebugPreview => "debug_preview",
        }
    }
}

impl TriggerKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Init => "init",
            Self::Contact => "contact",
            Self::Local => "local",
        }
    }

    /// The classification the table applies to a map script number.
    #[must_use]
    pub const fn of_script(script: u32) -> Self {
        match script {
            0 => Self::Init,
            100..=199 => Self::Contact,
            _ => Self::Local,
        }
    }
}

/// One row of the trigger-map table: what the chain says about the field state
/// an event's launching trigger implies.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TriggerMapEntry {
    /// The independently observed mechanism that starts this event from the
    /// field. A row exists only when such a direct origin was found.
    pub entry_source: EntrySource,
    /// The launching map, when the analysis resolved exactly one. `None` is a
    /// row with several candidates: a generic contact event that runs on
    /// whichever map used it, which this session will not guess.
    pub map: Option<u32>,
    /// Every launching map the analysis found, in the table's order.
    pub candidates: Vec<u32>,
    /// The trigger mechanisms behind those launches.
    pub kinds: Vec<TriggerKind>,
    /// `map:script:line` for each launch, verbatim from the table, for the
    /// session's own diagnostic.
    pub triggers: String,

    pub stand: u32,
    pub stand_source: StandSource,
    /// `[cfg+0x08]` in ticks, when a launch gate on condition base 04 fixes a
    /// lower bound; `None` when the chain fixes no time.
    pub clock_ticks: Option<i32>,
    /// The whole interval that gate allows, as the table printed it.
    pub clock_window: String,
    /// Config event flags the walked launch gate requires set.
    pub flags_set: Vec<u32>,
    /// Config event flags the walked launch gate requires clear.
    pub flags_clear: Vec<u32>,
    /// The chain's verdict key for the row.
    pub verdict: String,
    /// The map the static chain read this event's own script as displaying
    /// before its first content line, or `None` when it displays none.
    ///
    /// **Stated, never applied.** The chain cannot tell a load on the console's
    /// path from one inside the script's flag-8000 debug block; [`own_map_path`]
    /// decides that from the payload. The column exists so a report can print
    /// what the chain read beside what the bytes say.
    pub own_map: Option<u32>,
    /// Selected-map-specific context. Aggregate row fields remain available
    /// for reports; simulation must use this record for the chosen map.
    pub origins: Vec<TriggerMapOrigin>,
}

impl TriggerMapEntry {
    /// Whether this row names one map to enter on. A row with several
    /// candidates is reported and left alone.
    #[must_use]
    pub fn preloadable(&self) -> bool {
        self.map.is_some() || !self.candidates.is_empty()
    }

    /// Every row represents a direct field-origin entry and therefore needs
    /// the source map before its first event command. An unresolved NPC row
    /// still requires one even though static analysis could not name it.
    #[must_use]
    pub const fn requires_preload(&self) -> bool {
        true
    }

    #[must_use]
    pub fn origin(&self, map: u32) -> Option<&TriggerMapOrigin> {
        self.origins.iter().find(|origin| origin.map == map)
    }
}

/// Field state proved for one selected source map.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TriggerMapOrigin {
    pub map: u32,
    /// Kind of the deterministic selected launch alternative.
    pub kinds: Vec<TriggerKind>,
    pub selected_trigger: String,
    /// Every observed alternative on this map, for diagnostics.
    pub triggers: String,
    pub stand: u32,
    pub stand_source: StandSource,
    pub clock_ticks: Option<i32>,
    pub clock_window: String,
    pub flags_set: Vec<u32>,
    pub flags_clear: Vec<u32>,
    /// More than one launch alternative exists on this map and their state
    /// requirements are not identical. Only requirements common to every
    /// alternative are retained above.
    pub context_ambiguous: bool,
    pub alternative_count: usize,
}

/// One command in an event's entry payload that can put a map on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapDisplayCommand {
    /// Offset in the EVD payload.
    pub offset: usize,
    pub opcode: u8,
    pub argument: u8,

    pub map: Option<u32>,
    /// The offset lies inside a flag-8000 block whose commands run only when
    /// the flag is **set** ([`crate::debug_block::DebugGate::enters_when_set`]).
    pub debug_gated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AuthoredPreviewPose {
    pub offset: usize,
    pub position: [f32; 3],
}

impl MapDisplayCommand {
    #[must_use]
    pub fn name(&self) -> &'static str {
        crate::commands::table::info(self.opcode).name
    }
}

/// What the entry payload says about the event owning a map of its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OwnMapPath {
    /// No command in the payload can display a map.
    None,
    /// Every such command is inside a flag-8000 debug block, so a console run
    /// executes none of them: the map the event plays on came from the trigger.
    DebugOnly { commands: Vec<MapDisplayCommand> },
    /// At least one real map source is outside every debug block.
    ConsolePath {
        first: MapDisplayCommand,
        outside: usize,
        total: usize,
    },
}

impl OwnMapPath {
    /// Whether the event owns the map it plays on, so the trigger entry does
    /// nothing.
    #[must_use]
    pub const fn owns_its_map(&self) -> bool {
        matches!(self, Self::ConsolePath { .. })
    }
}

pub fn map_display_commands(
    payload: &[u8],
    decode_limit: usize,
    marker_limit: usize,
) -> Vec<MapDisplayCommand> {
    let scan = crate::debug_block::scan(payload, decode_limit, marker_limit).unwrap_or_default();
    let blocks: Vec<(usize, usize)> = scan
        .gates
        .iter()
        .filter(|gate| gate.enters_when_set())
        .filter_map(|gate| gate.block)
        .collect();
    let Ok(script) = lycoris_formats::evd::Script::parse(payload, decode_limit, marker_limit)
    else {
        return Vec::new();
    };
    let end = script.payload().len();
    let mut found = Vec::new();

    let mut slots: [Option<(Option<u32>, bool)>; 4] = [None; 4];
    let mut offset = lycoris_formats::evd::ENTRY_OFFSET;
    while offset + 4 <= end {
        let Ok(instruction) = script.instruction(offset) else {
            break;
        };
        let opcode = instruction.opcode();
        let argument = instruction.argument();
        let gated = blocks
            .iter()
            .any(|(start, stop)| offset >= *start && offset < *stop);
        match opcode {
            0x40 => {
                let slot = usize::from(argument & 3);
                let map = (argument & 0x80 == 0)
                    .then(|| {
                        instruction
                            .operands
                            .as_chunks::<4>()
                            .0
                            .first()
                            .map(|chunk| u32::from(u32::from_le_bytes(*chunk) as u16))
                    })
                    .flatten();
                slots[slot] = Some((map, gated));
                if slot == 0 {
                    found.push(MapDisplayCommand {
                        offset,
                        opcode,
                        argument,
                        map,
                        debug_gated: gated,
                    });
                }
            }

            0x43 => slots[usize::from(argument & 3)] = None,

            0x44 => {
                if let Some((map, load_gated)) = slots[1] {
                    found.push(MapDisplayCommand {
                        offset,
                        opcode,
                        argument,
                        map,
                        debug_gated: gated || load_gated,
                    });
                    slots[0] = Some((map, gated || load_gated));
                    slots[1] = None;
                }
            }

            _ => {}
        }
        let next = instruction.next_offset();
        if next <= offset {
            break;
        }
        offset = next;
    }
    found
}

#[must_use]
pub fn authored_preview_pose(
    payload: &[u8],
    preview_map: u32,
    current_character: u16,
    decode_limit: usize,
    marker_limit: usize,
) -> Option<AuthoredPreviewPose> {
    let scan = crate::debug_block::scan(payload, decode_limit, marker_limit).ok()?;
    let blocks: Vec<(usize, usize)> = scan
        .gates
        .iter()
        .filter(|gate| gate.enters_when_set())
        .filter_map(|gate| gate.block)
        .collect();
    // Anchor the retail prefix specifically after the debug block that
    // displayed this preview map. A later unrelated debug block must not make
    // us skip retail commands that precede it.
    let preview_source = map_display_commands(payload, decode_limit, marker_limit)
        .into_iter()
        .find(|command| command.debug_gated && command.map == Some(preview_map))?;
    let preview_gate = scan
        .gates
        .iter()
        .filter(|gate| gate.enters_when_set())
        .filter(|gate| {
            gate.block.is_some_and(|(start, stop)| {
                preview_source.offset >= start && preview_source.offset < stop
            })
        })
        .max_by_key(|gate| gate.block.map(|(_, stop)| stop))?;
    let (_, retail_start) = preview_gate.block?;
    let script = lycoris_formats::evd::Script::parse(payload, decode_limit, marker_limit).ok()?;
    let end = script.payload().len();
    let mut bypassed_until = retail_start;
    // Prove that no earlier retail edge jumps around the selected preview
    // gate and into or beyond the candidate prefix. The gate itself is the
    // one expected edge: flag 8000 clear lands exactly at `retail_start`.
    let mut offset = lycoris_formats::evd::ENTRY_OFFSET;
    while offset < retail_start {
        let instruction = script.instruction(offset).ok()?;
        let next = instruction.next_offset();
        if next <= offset {
            return None;
        }
        let gated = blocks
            .iter()
            .any(|(start, stop)| offset >= *start && offset < *stop);
        if !gated {
            match instruction.opcode() {
                0x00 | 0x05 => return None,
                0x02 => {
                    let words = instruction.operands.as_chunks::<4>().0;
                    let control = u32::from_le_bytes(*words.first()?);
                    let kind = (control >> 24) as u8;
                    let consumed = if kind == 0 { 4 } else { 12 };
                    let displacement = ((control << 8) as i32 >> 8) as i64 * 4;
                    let base = offset.checked_add(4 + consumed)?;
                    let target =
                        usize::try_from(i64::try_from(base).ok()?.checked_add(displacement)?)
                            .ok()?;
                    if offset == preview_gate.offset {
                        if target != retail_start {
                            return None;
                        }
                    } else {
                        if target <= offset {
                            return None;
                        }
                        bypassed_until = bypassed_until.max(target);
                    }
                }
                _ => {}
            }
        }
        offset = next;
    }
    if offset != retail_start {
        return None;
    }
    while offset + 4 <= end {
        let instruction = script.instruction(offset).ok()?;
        let next = instruction.next_offset();
        if next <= offset {
            return None;
        }
        let gated = blocks
            .iter()
            .any(|(start, stop)| offset >= *start && offset < *stop);
        if !gated {
            // These commands leave the straight-line cast/setup prefix: they
            // enter another script, seek, animate, move the map, drive the
            // camera/fade, or begin dialogue. A later position is scene
            // choreography rather than inherited field context.
            if matches!(
                instruction.opcode(),
                0x01 | 0x04 | 0x0d | 0x1b | 0x23 | 0x40 | 0x42 | 0x44 | 0x50..=0x5a | 0x67 | 0x89
            ) {
                return None;
            }
            if instruction.opcode() == 0x03 {
                let words = instruction.operands.as_chunks::<4>().0;
                let kind = u32::from_le_bytes(*words.first()?) as u8;
                if kind != 0x02 {
                    return None;
                }
            }
            match instruction.opcode() {
                0x00 | 0x05 => return None,
                0x02 => {
                    let words = instruction.operands.as_chunks::<4>().0;
                    let control = u32::from_le_bytes(*words.first()?);
                    let kind = (control >> 24) as u8;
                    let consumed = if kind == 0 { 4 } else { 12 };
                    let displacement = ((control << 8) as i32 >> 8) as i64 * 4;
                    let base = offset.checked_add(4 + consumed)?;
                    let target =
                        usize::try_from(i64::try_from(base).ok()?.checked_add(displacement)?)
                            .ok()?;
                    if target <= offset {
                        return None;
                    }
                    bypassed_until = bypassed_until.max(target);
                }
                0x30 => {
                    let argument = instruction.argument();
                    let explicit_target = argument & 1 != 0;
                    let source_code = (argument >> 5) & 7;
                    let offset_mode = (argument >> 3) & 3;
                    let words = instruction.operands.as_chunks::<4>().0;
                    if !explicit_target {
                        return None;
                    }
                    let target = u32::from_le_bytes(*words.first()?);
                    let targets_current = target == u32::from(current_character) || target == 9900;
                    if !targets_current {
                        offset = next;
                        continue;
                    }
                    if offset >= bypassed_until && source_code == 4 && offset_mode == 0 {
                        let control = u32::from_le_bytes(*words.get(1)?);
                        if control & 0xffff == 0 && control & 0x1_0000 != 0 {
                            let position = [
                                f32::from_bits(u32::from_le_bytes(*words.get(2)?)),
                                f32::from_bits(u32::from_le_bytes(*words.get(3)?)),
                                f32::from_bits(u32::from_le_bytes(*words.get(4)?)),
                            ];
                            if position.iter().all(|lane| lane.is_finite()) {
                                return Some(AuthoredPreviewPose { offset, position });
                            }
                        }
                    }
                    // The first current-character position owns the setup
                    // slot. If it is not the narrow absolute snap above, do
                    // not search through choreography for a later candidate.
                    return None;
                }
                _ => {}
            }
        }
        offset = next;
    }
    None
}

/// [`map_display_commands`] read as the own-map verdict.
#[must_use]
pub fn own_map_path(payload: &[u8], decode_limit: usize, marker_limit: usize) -> OwnMapPath {
    let commands = map_display_commands(payload, decode_limit, marker_limit);
    if commands.is_empty() {
        return OwnMapPath::None;
    }
    let outside: Vec<MapDisplayCommand> = commands
        .iter()
        .copied()
        .filter(|command| !command.debug_gated)
        .collect();
    match outside.first() {
        Some(first) => OwnMapPath::ConsolePath {
            first: *first,
            outside: outside.len(),
            total: commands.len(),
        },
        None => OwnMapPath::DebugOnly { commands },
    }
}

/// [`own_map_path`] restricted to the map the chain called this event's own.
/// A dynamic source is retained conservatively because its runtime map may be
/// `own_map`; a literal different map is a later/alternate transition.
#[must_use]
pub fn own_map_source_path(
    payload: &[u8],
    own_map: u32,
    decode_limit: usize,
    marker_limit: usize,
) -> OwnMapPath {
    let commands: Vec<_> = map_display_commands(payload, decode_limit, marker_limit)
        .into_iter()
        .filter(|command| command.map.is_none_or(|map| map == own_map))
        .collect();
    if commands.is_empty() {
        return OwnMapPath::None;
    }
    let outside: Vec<_> = commands
        .iter()
        .copied()
        .filter(|command| !command.debug_gated)
        .collect();
    match outside.first() {
        Some(first) => OwnMapPath::ConsolePath {
            first: *first,
            outside: outside.len(),
            total: commands.len(),
        },
        None => OwnMapPath::DebugOnly { commands },
    }
}

/// The map a direct field-origin row makes the session enter by default.
///
/// The launch provenance is earlier than every event-body command, so the
/// payload cannot veto it. For a multi-map event the checked-in candidate list
/// is sorted and its first source-valid map is the documented preview default.
/// An unresolved NPC row has no default.
#[must_use]
pub fn entry_map(entry: &TriggerMapEntry) -> Option<u32> {
    entry.map.or_else(|| entry.candidates.first().copied())
}

/// A requested starting map is valid when it is one of the retained
/// source-valid candidates and has its selected-map context in the same row.
pub fn entry_map_with_override(
    entry: &TriggerMapEntry,
    requested: Option<u32>,
) -> Result<Option<u32>, EntryMapError> {
    let Some(requested) = requested else {
        return Ok(entry_map(entry));
    };
    if entry.candidates.contains(&requested) && entry.origin(requested).is_some() {
        return Ok(Some(requested));
    }
    Err(EntryMapError {
        requested,
        candidates: entry.candidates.clone(),
    })
}

/// A starting-map override contradicted all source-valid launch maps.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EntryMapError {
    pub requested: u32,
    pub candidates: Vec<u32>,
}

impl std::fmt::Display for EntryMapError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            out,
            "starting map {} is not one of the source-valid candidates {:?}",
            self.requested, self.candidates
        )
    }
}

impl std::error::Error for EntryMapError {}

/// The payload bound the event commands already use for a decoded EVD.
pub const DECODE_LIMIT: usize = 16 * 1024 * 1024;
/// The marker bound the debug-block census already uses.
pub const MARKER_LIMIT: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StandPose {
    pub authored: [f32; 3],
    /// Euler angles in radians.
    pub rotation: [f32; 3],

    pub empty: bool,
}

pub const STAND_ROTATION_SCALE_BITS: u32 = 0x3AC9_0FDB;

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EntryContext {
    /// `[cfg+0x84A]`: the map in bits 0-9, the stand in bits 10-15.
    pub word: u16,
    /// `[cfg+0x810]`, the saved entry position quad.
    pub position: [f32; 4],
    /// `[cfg+0x820]`, the saved entry rotation quad.
    pub rotation: [f32; 4],

    pub written: bool,
}

impl EntryContext {
    pub const fn stand(self) -> u32 {
        (self.word >> 10) as u32
    }

    pub const fn map(self) -> u32 {
        (self.word & 0x03FF) as u32
    }

    pub fn set_map(&mut self, map: u16) {
        self.word = map | (((self.word >> 10) & 0x3F) << 10);
        self.written = true;
    }

    pub fn set_stand(&mut self, stand: u32) {
        self.word = (self.word & 0x03FF) | (((stand & 0x3F) as u16) << 10);
        self.written = true;
    }

    pub fn set_saved(&mut self, position: Option<[f32; 4]>, rotation: Option<[f32; 4]>) {
        self.position = position.unwrap_or_default();
        self.rotation = rotation.unwrap_or_default();
        self.written = true;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Command1c {
    pub map: Option<u16>,

    pub stand: Option<u32>,

    pub abstraction: bool,

    pub position: Option<[f32; 4]>,

    pub rotation: Option<[f32; 4]>,
    /// Operand words consumed.
    pub words: usize,
}

pub fn command_1c(argument: u8, operands: &[u32]) -> Command1c {
    let mut out = Command1c::default();
    let mut cursor = 0usize;
    let word0 = if argument & 3 != 0 {
        let value = operands.first().copied().unwrap_or_default();
        cursor = 1;
        value
    } else {
        0
    };
    if argument & 1 != 0 {
        out.map = Some((word0 & 0xFFFF) as u16);
    }
    if argument & 2 != 0 {
        let stand = word0 >> 16;
        out.abstraction = stand >= ABSTRACTION_STAND_BASE;
        out.stand = Some(stand);
    }
    let quad = |cursor: &mut usize| -> [f32; 4] {
        let mut lanes = [0.0f32, 0.0, 0.0, 1.0];
        for lane in lanes.iter_mut().take(3) {
            *lane = f32::from_bits(operands.get(*cursor).copied().unwrap_or_default());
            *cursor += 1;
        }
        lanes
    };
    if argument & 4 != 0 {
        out.position = Some(quad(&mut cursor));
    }
    if argument & 8 != 0 {
        out.rotation = Some(quad(&mut cursor));
    }
    out.words = cursor;
    out
}

pub const ABSTRACTION_STAND_BASE: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EntryStand {
    pub character: u32,
    /// The stand number this pose came from.
    pub stand: u32,
    /// The map the stand table belongs to.
    pub map: u32,

    pub position: [f32; 3],
    pub rotation: [f32; 3],
    /// Whether the Y is the snapped ground height or the record's authored
    /// hint (no landscape answered).
    pub snapped: bool,

    pub ground: Option<crate::movement::GroundHit>,
}

#[cfg(test)]
#[path = "../tests/unit/trigger_entry/tests.rs"]
mod tests;
