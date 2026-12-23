use lycoris_assets::animation::{Pose, Scratch};
use lycoris_audio::{
    adpcm,
    bank::{SeBank, SeBankSet},
    sequencer::{Synth, VoiceEvent},
    voice,
    voice_schedule::{VOICE_BANK_SLOT, voice_play_se},
};
use lycoris_core::{DiskIndex, GameBuild, digest::Digest};
use lycoris_engine::native_sound::RECORDING_LANES;
use lycoris_engine::{
    actors::ActorId,
    animation_driver::{
        ActorPose, ClipAddress, EzProcessor, EzResolution, PoseOutcome, PoseRequest, ResolvedClip,
        TRACK_NAME_BYTES,
    },
    complement::ClipFacts,
    face::{FaceFacts, FaceTable, TextureOrderFaces},
    head_look::LookAttributes,
    movement::{CrossSegment, GroundHit},
    world::{
        DynamicsRig, EventAssets, LookFacts, PackageFacts, ParticleEmitterSpec, ParticlePack,
        VoiceLength, VoiceLipEnvelope,
    },
};
use lycoris_formats::{
    catalog, chain,
    fas::{self, Limits},
    fisp,
    kods::Kods,
    rlf,
    seqw::{SOUND_KINDS, SoundIndex},
    slz,
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
    ssf, vfs,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    sync::Arc,
};

mod actor_material_gap;
mod actor_particles;
mod background_globals;
mod background_nodes;
pub use background_nodes::{PreparedVisibilityTree, visibility_tree};
mod bgm_work;
mod combat_sound;
mod combat_source;
pub mod condition_census;
#[cfg(feature = "step2-debug")]
mod debug_tools;
mod dnal_height;
mod embedded;
mod fall_ground;
mod field_landscape;
mod field_motion;
mod fog;
pub mod item_names;
pub mod item_window;
mod link_frame;
pub mod map_object_animation;
mod map_particles;
pub mod map_preparation;
mod native_sound_banks;
pub mod native_sound_source;
pub mod native_visual;
pub mod preparation_service;
mod proper_names;
mod retained_clips;
pub mod session_initializer;
mod task_artifact;
pub mod trigger_maps;
pub mod voice_source;
mod warp_data;
pub use warp_data::WarpSource;
mod world_wind;

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Datacenter index slot holding the disk-186 external table (`lw a0, 0x8(v1)`).
const LOW_TABLE_SLOT: usize = 0;
/// Datacenter index slot holding the disk-187 external table (`lw a0, 0x2c(v1)`).
const HIGH_TABLE_SLOT: usize = 9;
/// Bytes the sound index may reach.
const VOICE_INDEX_LIMIT: u64 = 8 * 1024 * 1024;
/// Bytes one voice container may reach.
const VOICE_BODY_LIMIT: u64 = 64 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Event-file directory
// ---------------------------------------------------------------------------

pub struct EventFiles {
    retained_archives: BTreeMap<(bool, u32, u32), Arc<[u8]>>,
    index: Vec<u8>,
    low: Vec<u8>,
    high: Vec<u8>,
    low_file: Option<u32>,
    high_file: Option<u32>,
    low_bytes: u64,
    high_bytes: u64,
}

impl EventFiles {
    pub fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let size = source.size(DiskIndex(5))?;
        if size > DECODE_LIMIT as u64 {
            return Err(invalid(
                "datacenter index exceeds the read limit".to_owned(),
            ));
        }
        let index = source.read_range(DiskIndex(5), 0, size)?;
        Kods::parse(&index, 0)?;
        let low_bytes = source.size(DiskIndex(186)).unwrap_or(0);
        let high_bytes = source.size(DiskIndex(187)).unwrap_or(0);
        Ok(Self {
            retained_archives: BTreeMap::new(),
            index,
            low: Vec::new(),
            high: Vec::new(),
            low_file: None,
            high_file: None,
            low_bytes,
            high_bytes,
        })
    }

    fn table_base(&self, slot: usize) -> io::Result<usize> {
        Kods::parse(&self.index, 0)?
            .internal_address(slot)?
            .ok_or_else(|| invalid(format!("datacenter index slot {slot} is empty")))
    }

    /// Number of addressable event files in a table. The last entry is the
    /// terminator `external_span` needs, so it is not a file.
    pub fn file_count(&self, high: bool) -> io::Result<usize> {
        let base = self.table_base(if high {
            HIGH_TABLE_SLOT
        } else {
            LOW_TABLE_SLOT
        })?;
        Ok(Kods::parse(&self.index, base)?.count.saturating_sub(1))
    }

    fn disk(&self, high: bool) -> DiskIndex {
        DiskIndex(if high { 187 } else { 186 })
    }

    fn record(
        &mut self,
        source: &dyn AssetSource,
        high: bool,
        file: u32,
    ) -> io::Result<Option<&[u8]>> {
        if high && self.high_file == Some(file) {
            return Ok(Some(&self.high));
        }
        if !high && self.low_file == Some(file) {
            return Ok(Some(&self.low));
        }
        let base = self.table_base(if high {
            HIGH_TABLE_SLOT
        } else {
            LOW_TABLE_SLOT
        })?;
        let region = if high {
            self.high_bytes
        } else {
            self.low_bytes
        };
        let span = Kods::parse(&self.index, base)?.external_span(file as usize, region)?;
        let Some(span) = span else { return Ok(None) };
        if span.end <= span.start {
            return Ok(None);
        }
        let bytes = source.read_range(self.disk(high), span.start, span.end - span.start)?;
        self.retained_archives
            .retain(|(bank, owner, _), _| *bank != high || *owner == file);
        if high {
            self.high = bytes;
            self.high_file = Some(file);
            Ok(Some(&self.high))
        } else {
            self.low = bytes;
            self.low_file = Some(file);
            Ok(Some(&self.low))
        }
    }

    fn file_ready(&mut self, source: &dyn AssetSource, high: bool, file: u32) -> io::Result<bool> {
        let Some(record) = self.record(source, high, file)? else {
            return Ok(false);
        };
        Kods::parse(record, 0)?;
        Ok(true)
    }

    /// The decoded inner archive [`Self::script_payload`] kept for a script:
    /// member 0 is the script, member 1 its message container.
    pub fn retained_archive(&self, high: bool, file: u32, script: u32) -> Option<&[u8]> {
        self.retained_archives
            .get(&(high, file, script))
            .map(|inner| &inner[..])
    }

    /// Drop every kept inner archive, for walks over the whole table.
    pub fn clear_retained(&mut self) {
        self.retained_archives.clear();
    }

    /// The scripts an event file holds, as `Kods` member numbers. Member 0 is
    /// absent in every shipped record, so script numbering starts at 1.
    pub fn scripts(
        &mut self,
        source: &dyn AssetSource,
        high: bool,
        file: u32,
    ) -> io::Result<Vec<usize>> {
        let Some(record) = self.record(source, high, file)? else {
            return Ok(Vec::new());
        };
        let kods = Kods::parse(record, 0)?;
        let mut out = Vec::new();
        for slot in 0..kods.count {
            // A slot pointing past the record holds nothing loadable; it is
            // left out without hiding the others (each slot resolves on its
            // own).
            if matches!(kods.internal_address(slot), Ok(Some(_))) {
                out.push(slot);
            }
        }
        Ok(out)
    }

    /// The `EVD\x01` payload for one `(file, script)` pair.
    pub fn script_payload(
        &mut self,
        source: &dyn AssetSource,
        high: bool,
        file: u32,
        script: u32,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let Some(record) = self.record(source, high, file)? else {
            return Ok(None);
        };
        let kods = Kods::parse(record, 0)?;
        let Some(offset) = (script as usize)
            .lt(&kods.count)
            .then(|| kods.internal_address(script as usize))
            .transpose()?
            .flatten()
        else {
            return Ok(None);
        };
        let block = record
            .get(offset..)
            .ok_or_else(|| invalid("script member outside the record".to_owned()))?;
        let header = slz::Header::parse(block)?;
        let end = 16usize
            .checked_add(header.compressed_size as usize)
            .ok_or_else(|| invalid("SLZ extent overflow".to_owned()))?;
        let payload = block
            .get(16..end)
            .ok_or_else(|| invalid("truncated SLZ member".to_owned()))?;
        let mut scratch = Vec::new();
        let payload = if header.encrypted {
            scratch
                .try_reserve_exact(payload.len())
                .map_err(io::Error::other)?;
            scratch.extend_from_slice(payload);
            slz::decrypt(&mut scratch);
            scratch.as_slice()
        } else {
            payload
        };
        let inner =
            slz::decode_payload(payload, header.mode, header.raw_size as usize, DECODE_LIMIT)?;
        let inner_kods = Kods::parse(&inner, 0)?;
        // Member 0 is the EVD; sizing to the next *distinct* live offset is the
        // aliased-slot rule the container census already settled on.
        let slices = inner_kods.internal_slices()?;
        let Some(entry) = slices.iter().find(|slice| slice.slot == 0) else {
            return Ok(None);
        };
        let bytes = inner
            .get(entry.offset..entry.offset + entry.bytes)
            .ok_or_else(|| invalid("EVD member outside the decoded record".to_owned()))?;
        if bytes.get(..4) != Some(b"EVD\x01") {
            return Ok(None);
        }
        let payload = Arc::from(bytes);
        let key = (high, file, script);
        if !self.retained_archives.contains_key(&key) {
            let retained = self
                .retained_archives
                .values()
                .map(|a| a.len())
                .sum::<usize>();
            if retained.saturating_add(inner.len()) > 64 * 1024 * 1024
                || self.retained_archives.len() >= 4096
            {
                return Err(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "event archive cache full (64 MiB or 4096 archives)",
                ));
            }
            self.retained_archives.insert(key, Arc::from(inner));
        }
        Ok(Some(payload))
    }
}

// ---------------------------------------------------------------------------
// Voice lengths
// ---------------------------------------------------------------------------

pub struct VoiceLengths {
    index: Option<SoundIndex>,
    cache: BTreeMap<u32, Option<VoiceFacts>>,
    hits: u64,
    misses: u64,
}

#[derive(Debug, Clone)]
struct VoiceFacts {
    length: VoiceLength,
    lip: Option<VoiceLipEnvelope>,
}

impl Default for VoiceLengths {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceLengths {
    #[must_use]
    pub fn new() -> Self {
        Self {
            index: None,
            cache: BTreeMap::new(),
            hits: 0,
            misses: 0,
        }
    }

    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits
    }

    #[must_use]
    pub fn misses(&self) -> u64 {
        self.misses
    }

    /// The body length of one kind-3 alias.
    pub fn length(
        &mut self,
        source: &dyn AssetSource,
        alias: u32,
    ) -> io::Result<Option<VoiceLength>> {
        if let Some(cached) = self.cache.get(&alias) {
            if cached.is_some() {
                self.hits = self.hits.saturating_add(1);
            } else {
                self.misses = self.misses.saturating_add(1);
            }
            return Ok(cached.as_ref().map(|facts| facts.length));
        }
        let resolved = self.resolve(source, alias)?;
        let found = resolved.is_some();
        let length = resolved.as_ref().map(|facts| facts.length);
        self.cache.insert(alias, resolved);
        if found {
            self.hits = self.hits.saturating_add(1);
        } else {
            self.misses = self.misses.saturating_add(1);
        }
        Ok(length)
    }

    /// The immutable lip envelope decoded beside the body length. This does
    /// not alter length hit/miss counters: the face asks once per Run while a
    /// voice is live, whereas those counters describe voice resolution.
    pub fn lip(
        &mut self,
        source: &dyn AssetSource,
        alias: u32,
    ) -> io::Result<Option<VoiceLipEnvelope>> {
        if !self.cache.contains_key(&alias) {
            let resolved = self.resolve(source, alias)?;
            self.cache.insert(alias, resolved);
        }
        Ok(self
            .cache
            .get(&alias)
            .and_then(Option::as_ref)
            .and_then(|facts| facts.lip.clone()))
    }

    fn resolve(&mut self, source: &dyn AssetSource, alias: u32) -> io::Result<Option<VoiceFacts>> {
        if self.index.is_none() {
            self.index = Some(SoundIndex::load(source, VOICE_INDEX_LIMIT)?);
        }
        let Some(index) = self.index.as_ref() else {
            return Ok(None);
        };
        let Some(entry) = SOUND_KINDS
            .iter()
            .find(|entry| entry.kind == lycoris_engine::world::audio::VOICE_KIND)
        else {
            return Ok(None);
        };
        let table = index.table(entry)?;
        let Ok(slot) = table.slot_of(alias) else {
            return Ok(None);
        };
        let disk_bytes = source.size(table.disk())?;
        let Some(range) = table.span(slot, disk_bytes)? else {
            return Ok(None);
        };
        let length = range.end - range.start;
        if length == 0 || length > VOICE_BODY_LIMIT {
            return Ok(None);
        }
        let bytes = source.read_range(table.disk(), range.start, length)?;
        let lip = parse_voice_lip(&bytes)?;
        let Ok(bank) = SeBank::load(VOICE_BANK_SLOT, format!("voice:{alias}"), bytes) else {
            return Ok(None);
        };
        let mut banks = SeBankSet::new();
        banks.insert(bank);

        let mut synth = Synth::new();
        if synth
            .play_se(&banks, &voice_play_se(VOICE_BANK_SLOT))?
            .is_none()
        {
            return Ok(None);
        }
        let mut found = None;
        for event in synth.frame(&banks) {
            if let VoiceEvent::KeyOn {
                zone_offset, key, ..
            } = event
            {
                found = Some((*zone_offset, key.pitch));
                break;
            }
        }
        let Some((zone_offset, pitch)) = found else {
            return Ok(None);
        };
        let Some(bank) = banks.slot(VOICE_BANK_SLOT) else {
            return Ok(None);
        };
        let Some(zone) = bank
            .programs()
            .iter()
            .flat_map(|program| program.zones.iter())
            .find(|zone| zone.offset == zone_offset)
        else {
            return Ok(None);
        };
        let Some(body) = bank.zone_body(zone) else {
            return Ok(None);
        };
        let span = adpcm::Span::scan(body);
        let samples = (span.audible_blocks as u64).saturating_mul(adpcm::BLOCK_SAMPLES as u64);
        let sample_rate = voice::pitch_to_hz(pitch);
        if samples == 0 || sample_rate == 0 {
            return Ok(None);
        }
        Ok(Some(VoiceFacts {
            length: VoiceLength {
                samples,
                sample_rate,
            },
            lip,
        }))
    }
}

/// The battle window tables (4264 bytes) for `build`, as the battle reads them.
#[must_use]
pub fn battle_window_native(build: GameBuild) -> &'static [u8] {
    embedded::battle_window_native(build)
}

pub fn parse_voice_lip(bytes: &[u8]) -> io::Result<Option<VoiceLipEnvelope>> {
    const HEADER: usize = 0x10;
    const MAX_LIP_ENTRIES: usize = 0x1000;

    fn u32_at(bytes: &[u8], at: usize) -> io::Result<u32> {
        let raw = bytes
            .get(at..at.saturating_add(4))
            .ok_or_else(|| invalid("voice lip word is outside the container".to_owned()))?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn segments(bytes: &[u8], start: usize, end: usize) -> io::Result<Vec<(usize, [u8; 4])>> {
        let mut out = Vec::new();
        let mut at = start;
        while at.saturating_add(HEADER) <= end {
            let magic = bytes.get(at..at + 4).ok_or_else(|| {
                invalid("voice segment magic is outside the container".to_owned())
            })?;
            let step = usize::try_from(u32_at(bytes, at + 4)?)
                .map_err(|_| invalid("voice segment size does not fit usize".to_owned()))?;
            if step == 0 {
                break;
            }
            let next = at
                .checked_add(step)
                .ok_or_else(|| invalid("voice segment size overflows".to_owned()))?;
            out.push((at, [magic[0], magic[1], magic[2], magic[3]]));

            if next > end {
                break;
            }
            at = next;
        }
        Ok(out)
    }

    for (outer, magic) in segments(bytes, 0, bytes.len())? {
        if magic != *b"LIP " {
            continue;
        }
        let size = usize::try_from(u32_at(bytes, outer + 8)?)
            .map_err(|_| invalid("LIP size does not fit usize".to_owned()))?;
        let end = outer
            .checked_add(size)
            .ok_or_else(|| invalid("LIP size overflows".to_owned()))?;
        if end > bytes.len() || end < outer.saturating_add(HEADER) {
            return Err(invalid("LIP segment extent is invalid".to_owned()));
        }
        for (inner, inner_magic) in segments(bytes, outer + HEADER, end)? {
            if inner_magic != *b"VSC " {
                continue;
            }
            let payload = inner
                .checked_add(HEADER)
                .ok_or_else(|| invalid("VSC payload overflows".to_owned()))?;
            let count = usize::try_from(u32_at(bytes, payload + 4)?)
                .map_err(|_| invalid("VSC count does not fit usize".to_owned()))?;
            if count > MAX_LIP_ENTRIES {
                return Err(invalid("VSC entry count exceeds 4096".to_owned()));
            }
            let key_offset = usize::try_from(u32_at(bytes, payload + 8)?)
                .map_err(|_| invalid("VSC key offset does not fit usize".to_owned()))?;
            let value_offset = usize::try_from(u32_at(bytes, payload + 12)?)
                .map_err(|_| invalid("VSC value offset does not fit usize".to_owned()))?;
            let keys_at = payload
                .checked_add(key_offset)
                .ok_or_else(|| invalid("VSC key offset overflows".to_owned()))?;
            let values_at = payload
                .checked_add(value_offset)
                .ok_or_else(|| invalid("VSC value offset overflows".to_owned()))?;
            let key_bytes = count
                .checked_mul(2)
                .ok_or_else(|| invalid("VSC key byte count overflows".to_owned()))?;
            let keys_raw = bytes
                .get(keys_at..keys_at.saturating_add(key_bytes))
                .ok_or_else(|| invalid("VSC keys extend past the container".to_owned()))?;
            let values = bytes
                .get(values_at..values_at.saturating_add(count))
                .ok_or_else(|| invalid("VSC values extend past the container".to_owned()))?;
            let keys: Vec<u16> = keys_raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|raw| u16::from_le_bytes([raw[0], raw[1]]))
                .collect();
            return VoiceLipEnvelope::new(Arc::from(keys), Arc::from(values)).map(Some);
        }
        return Ok(None);
    }
    Ok(None)
}

/// How one decoded `RMF1` container is addressed. Modes 2 and 3 key on the
/// event file/script or displayed map. Mode 1 keys on the character disk file
/// and the live action-data id read before selecting kind-7
/// member 1.
type RmfKey = (u8, i32, u32);

/// Segment-chain budget for one animation package.
const SEGMENT_LIMIT: usize = 4096;
/// `ssf::parse`'s command budget for the face's own modifier walk, the same
/// figure the modifier corpus tool uses.
const SSF_COMMAND_LIMIT: usize = 65_536;

/// `rlf::parse` budgets, the pair every landscape reader
/// uses: 255 groups (`GroupState`'s own ceiling) and one million triangles
/// cumulative.
const LANDSCAPE_GROUPS: usize = 255;
const LANDSCAPE_TRIANGLES: usize = 1_000_000;

const LANDSCAPE_QUERY_TRIANGLES: usize = LANDSCAPE_TRIANGLES;

const LANDSCAPE_EDGES: usize = 1_000_000;

/// FSS node budget for one model package.
const NODE_LIMIT: usize = 65_536;

/// One decoded map slot-5 landscape, with the group states the query mutates.
///
/// The `RLF2` bytes are held rather than the parsed `Landscape`: its borrowed
/// representation has no owned retention adapter. `rlf::parse` is re-run
/// per query against bytes already in memory. **This is provider cost, not
/// engine behaviour.**
struct LandscapeCache {
    bytes: Arc<Vec<u8>>,
    geometry_digest: [u8; 32],
    /// Complete immutable normal-triangle census; visibility is deliberately
    /// ignored. The triangle's exit byte is copied and preserved.
    exit_contacts: u64,

    states: Vec<lycoris_assets::landscape::GroupState>,
    authored: Arc<[lycoris_assets::landscape::GroupState]>,
    field_binding: Option<Result<field_landscape::Binding, String>>,
    field_prepared: bool,
    runtime_owner: Option<lycoris_engine::world::MapResource>,
    selectable: SelectableGroups,
}

/// The kind-0 groups 0x5A..0x5D a character's collision attribute opens,
/// and the write each one's live query state last took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SelectableGroups {
    /// The header the group lookup finds for 0x5A + index.
    headers: [Option<usize>; 4],
    /// The hidden bit the live state last took from the group's writes.
    applied: [Option<bool>; 4],
}

impl SelectableGroups {
    fn find(groups: &[rlf::Group<'_>]) -> Self {
        let mut headers = [None; 4];
        for (index, header) in (0u8..).zip(headers.iter_mut()) {
            *header = lycoris_assets::landscape::group_header_index(groups, 0, 0x5a + index);
        }
        Self {
            headers,
            applied: [None; 4],
        }
    }

    /// Bit i for each group 0x5A + i the landscape holds.
    fn present(&self) -> u8 {
        let mut bits = 0;
        for (index, header) in (0u8..).zip(self.headers) {
            if header.is_some() {
                bits |= 1u8 << index;
            }
        }
        bits
    }

    /// The hidden bit the group's last write gives, else its authored bit.
    fn desired(
        index: u8,
        authored: lycoris_assets::landscape::GroupState,
        writes: &lycoris_engine::background::LandscapeVisibility,
    ) -> bool {
        writes
            .group_hidden(0, 0, 0x5a + index)
            .unwrap_or(authored.flags & 0x8000 != 0)
    }

    /// The live states took every group's current write.
    fn sync(
        &mut self,
        authored: &[lycoris_assets::landscape::GroupState],
        writes: &lycoris_engine::background::LandscapeVisibility,
    ) {
        for (index, header) in (0u8..).zip(self.headers) {
            self.applied[usize::from(index)] = header
                .and_then(|header| authored.get(header).copied())
                .map(|authored| Self::desired(index, authored, writes));
        }
    }
}

impl Clone for LandscapeCache {
    fn clone(&self) -> Self {
        Self {
            bytes: self.bytes.clone(),
            geometry_digest: self.geometry_digest,
            exit_contacts: self.exit_contacts,
            states: self.authored.to_vec(),
            authored: self.authored.clone(),
            field_binding: self.field_binding.clone(),
            field_prepared: self.field_prepared,
            runtime_owner: None,
            selectable: SelectableGroups {
                applied: [None; 4],
                ..self.selectable
            },
        }
    }
}

impl LandscapeCache {
    fn reset_runtime(&mut self) {
        self.runtime_owner = None;
        self.selectable.applied = [None; 4];
        self.states.copy_from_slice(&self.authored);
        if let Some(Ok(binding)) = &mut self.field_binding {
            binding.reset();
        }
    }
    fn prepare_field_binding(
        &mut self,
        scene: Option<&[u8]>,
        saf: Option<Vec<u8>>,
        visibility: Option<Arc<lycoris_engine::background::VisibilityTree>>,
    ) {
        if self.field_prepared {
            return;
        }
        self.field_binding = scene.map(|scene| {
            rlf::parse(&self.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)
                .and_then(|landscape| {
                    field_landscape::Binding::prepare(&landscape, scene, saf, visibility)
                })
                .map_err(|error| error.to_string())
        });
        self.field_prepared = true;
    }
}

/// Bytes a single decoded member may reach. A member needing more is a finding.
/// Mods add motions to a character's sets, which grows its file and its
/// animation containers well past the disc's own sizes.
const DECODE_LIMIT: usize = 64 * 1024 * 1024;

const CAMERA_NAME_BYTES: usize = 16;

/// Nodes and commands one map scene tree may declare. `map_scene::prepare`
/// uses 65536 for the same walk.
const SCENE_NODE_LIMIT: usize = 65536;

fn scene_camera_name_equals(stored: &[u8; CAMERA_NAME_BYTES], query: &[u8]) -> bool {
    for index in 0..CAMERA_NAME_BYTES {
        let a = query.get(index).copied().unwrap_or(0);
        let b = stored.get(index).copied().unwrap_or(0);
        if a != b {
            return false;
        }
        if a == 0 {
            return true;
        }
    }
    true
}

#[derive(Debug, Clone, Copy)]
struct SceneCameraEntry {
    /// The node's own name, NUL padded to the compare width.
    name: [u8; CAMERA_NAME_BYTES],

    lens: lycoris_engine::camera_runtime::AuthoredLens,
    position: Option<[f32; 3]>,
    local_object: Option<lycoris_engine::camera_runtime::SceneObject>,
    target_name: Option<[u8; CAMERA_NAME_BYTES]>,
    target_position: Option<[f32; 3]>,
    target_local_object: Option<lycoris_engine::camera_runtime::SceneObject>,
    /// The record's +4 target node is nonzero.
    has_target: bool,
}

#[derive(Debug)]
struct SceneCameraTable {
    /// Slot 4 creates its controllers, or the map has none
    /// (`PreparedMapArchive::animation_attaches`); false fails the attach.
    animation_attaches: bool,
    environment_colour: Option<u32>,
    background_nodes: Option<background_nodes::Nodes>,
    entries: Arc<Vec<SceneCameraEntry>>,
    scene: Arc<[u8]>,
    animation: Option<Arc<[u8]>>,
}

/// Map setup halts animation by setting +3 bit 0x10, which the background pass
/// skips, on every entry of a node whose name starts with one of eight prefixes
/// or is one of four names.
fn halted_by_setting_map(name: &[u8]) -> bool {
    const PREFIXES: [&[u8]; 8] = [
        b"WLD_",
        b"EVA_",
        b"RailCam",
        b"AnimCam",
        b"BttlCam",
        b"FocusDepth",
        b"LFlareStr",
        b"LGlareStr",
    ];
    const NAMES: [&[u8]; 4] = [b"AmbientColor", b"FogColor", b"FogNear", b"FogFar"];
    PREFIXES.iter().any(|prefix| name.starts_with(prefix)) || NAMES.contains(&name)
}

const RAIL_CAMERA_PREFIX: &[u8] = b"RailCam";

const RAIL_POSITION_SLOT: u8 = 0;

struct MapRailCache {
    table: Arc<lycoris_engine::camera_rail::RailTable>,
    /// The map's slot-4 animation, parsed once. `None` when the owned parse was
    /// refused, which leaves every sample refused rather than guessed.
    animation: Option<Arc<fas::OwnedAnimation>>,
    /// Per [`lycoris_engine::camera_rail::RailTable::cameras`] entry, the
    /// `(track, channel)` of the camera node's and the target node's position
    /// channels.
    channels: Arc<[RailChannelPair]>,
    scratch: Scratch,
}

impl Clone for MapRailCache {
    fn clone(&self) -> Self {
        Self {
            table: self.table.clone(),
            animation: self.animation.clone(),
            channels: self.channels.clone(),
            scratch: Scratch::new(),
        }
    }
}
impl MapRailCache {
    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.animation.as_ref().map_or(0, |a| a.retained_bytes())
            + self.table.cameras.capacity()
                * std::mem::size_of::<lycoris_engine::camera_rail::RailCameraFacts>()
            + self
                .table
                .cameras
                .iter()
                .map(|c| {
                    c.points.capacity()
                        * std::mem::size_of::<lycoris_engine::camera_rail::RailControlPoint>()
                })
                .sum::<usize>()
            + std::mem::size_of_val(self.channels.as_ref())
            + self.scratch.retained_bytes()
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct RailChannelPair {
    camera: Option<(usize, usize)>,
    target: Option<(usize, usize)>,
}

fn rail_camera_index(name: &[u8]) -> Option<u8> {
    if name.len() != RAIL_CAMERA_PREFIX.len() + 2 || !name.starts_with(RAIL_CAMERA_PREFIX) {
        return None;
    }
    let tens = name[7];
    let units = name[8];
    if !tens.is_ascii_digit() || !units.is_ascii_digit() {
        return None;
    }
    Some((tens - b'0') * 10 + (units - b'0'))
}

fn rail_position_channel(animation: &fas::Animation<'_>, name: &[u8]) -> Option<(usize, usize)> {
    for (track_index, track) in animation.tracks.iter().enumerate() {
        if track.name_bytes() != name {
            continue;
        }
        for (channel_index, channel) in track.channels.iter().enumerate() {
            if channel.slot != RAIL_POSITION_SLOT || channel.axis & 0xf != 0 {
                continue;
            }
            match channel.class {
                None | Some(fas::ControllerClass::NoController) => continue,
                Some(_) => return Some((track_index, channel_index)),
            }
        }
    }
    None
}

/// Additional parsed animation storage per session. Refusal preserves the
/// existing raw-byte parse path; this host cache cannot change an asset answer.
pub const PARSED_CLIP_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// One animation package, decoded once and kept with the reusable sampler
/// storage it needs.
///
/// A bounded owned parse retains the exact parsed keys and metadata without a
/// self-reference. Package bytes remain available for the ordinary parse path
/// when the additional cache budget or allocation is refused. `Pose`,
/// `Scratch`, `Snapshot`, `Binding` and `ComplementReport` are prepared once.
/// **This is provider cost, not engine behaviour**: the engine's own animation
/// stage allocates nothing per tick.
struct ClipCache {
    bytes: Vec<u8>,
    parsed: Option<fas::OwnedAnimation>,
    pose: Pose,
    scratch: Scratch,
    snapshot: lycoris_assets::complement::Snapshot,
    binding: lycoris_assets::complement::Binding,
    report: lycoris_assets::complement::ComplementReport,
    tracks: usize,
    duration: f32,
    last_key_frame: f32,

    root_track: Option<usize>,
    root_rotation_track: Option<usize>,
    root_position_channel: Option<usize>,

    root_position_type: Option<i16>,

    root_rotation_type: Option<i16>,
    /// The names, so an [`ActorPose`] is labelled once per clip.
    names: Vec<Vec<u8>>,
}

#[derive(Default)]
struct RootProxy {
    position: Option<(usize, usize)>,
    rotation: Option<(usize, usize)>,
}

fn root_proxy(animation: &fas::Animation<'_>) -> RootProxy {
    let mut root = RootProxy::default();
    for (track_index, track) in animation.tracks.iter().enumerate() {
        if track.name_bytes() != b"MoveBox" {
            continue;
        }
        for (channel_index, channel) in track.channels.iter().enumerate() {
            if channel.axis & 15 != 0
                || channel.class.is_none()
                || channel.class == Some(fas::ControllerClass::NoController)
            {
                continue;
            }
            let target = match channel.slot {
                0 => &mut root.position,
                1 => &mut root.rotation,
                _ => continue,
            };
            if target.is_none() {
                *target = Some((track_index, channel_index));
            }
        }
    }
    root
}

type ModelKey = (u32, Option<u8>);

/// The session's asset provider over a read-only source — **the** provider,
/// the one `lycoris session-run` and `lycoris-viewer --play` both drive.
///
/// Every lookup here is small and bounded: a nested script's `Kods` member, a
/// map archive's script slot, one entity package's `RCAD` header, one animation
/// package, one map's `RLF2` landscape. Bulk preparation is the application's
/// loading service, whose package-byte caches feed the renderer and reach no
/// published tick; every answer *this* type gives is a simulation input, which
/// is why exactly one implementation of it exists.
///
/// The caches are provider cost, not engine behaviour: each is read at most
/// once per session, so a replayed span answers identically the second time.
type ActionScriptKey = (u32, u16, u8, Option<u32>);
type ActionScriptCache = BTreeMap<ActionScriptKey, Option<Arc<[u8]>>>;

pub struct SourceAssets {
    /// Owned, so the session's asset provider has no borrow to outlive.
    source: Box<dyn AssetSource>,
    /// Disc-5 message index captured at the host preparation boundary.
    message_index_metadata: Option<item_window::MessageIndexMetadata>,
    /// Bounded source-backed packing bytes prepared between script Runs.
    prepared_packing_files: BTreeMap<u16, Arc<[u8]>>,
    /// Buffers read back for a loading state, while the load holds them.
    disc_reads:
        std::collections::HashMap<lycoris_core::snapshot::disc::DiscKey, std::sync::Weak<[u8]>>,
    /// Snapshot of the eight-row selection; synchronized at the session boundary.
    packing_files: lycoris_engine::world::packing_files::PackingFiles,
    /// Present for [`SourceAssets::open`], which captures the same revision
    /// stamped into `PreparedIdentity`. Direct fixture providers have no
    /// source revision until their caller supplies one.
    source_revision: Option<String>,
    /// Startup identity prepared by open; fixtures have none.
    persistence_identity: Option<[u8; 32]>,
    host_aa_identity: Option<[u8; 32]>,
    /// Immutable combat tables and all authored AI lists, loaded outside the
    /// update.
    combat_source: combat_source::Cache,
    sound_banks: combat_sound::Cache,
    native_sound_banks: native_sound_banks::Cache,
    battle_face_icons_digest: Option<[u8; 32]>,
    /// Immutable BGM catalog/tables/body preparation; numeric work is service-owned.
    bgm_factory: Option<bgm_work::BgmSourceFactory>,
    preparation_client: Option<preparation_service::Client>,
    preparation_interests: Vec<(u32, preparation_service::Priority)>,
    preparation_displayed: Option<u32>,
    preparation_confirmed: Option<u32>,
    preparation_held: bool,
    preparation_adjacency: Option<(u32, Vec<u32>)>,
    /// True only inside the consuming, revision-bracketed startup batch.
    preparation_batch: bool,
    files: EventFiles,
    /// Dynamic mode-1 entries whose direct resources were loaded. Loading
    /// during play never recursively visits selectable entries. Provider state
    /// survives seeks; no entry is prepared twice.
    admitted_events: BTreeSet<(i32, u32)>,
    /// Direct map references discovered while loading those entries, waiting
    /// for the session to hand them to the presentation loader. The simulation
    /// provider and picture loader intentionally own separate source caches.
    pending_visual_maps: Vec<u32>,
    /// Decoded animation packages, keyed by `(disk, packed set, index)`. A
    /// clip is read from the source at most once per session.
    clips: BTreeMap<(u32, u32, u32), Option<ClipCache>>,
    /// Clips decoded from sources the engine retains, shared by equal bytes.
    retained_clips: retained_clips::RetainedClips<ClipCache>,
    active_retained_clip: Option<((u32, u32, u32), Option<ClipCache>)>,
    animation_scripts: BTreeMap<(u32, u32, u32), Option<Arc<[u8]>>>,
    field_motion: field_motion::Cache,
    parsed_clip_budget: usize,
    parsed_clip_bytes: usize,
    parsed_clip_count: u64,
    parsed_clip_fallbacks: u64,
    parsed_clip_allocation_refusals: u64,
    /// Decoded map script tables, keyed by map number. A map's slot-2 archive
    /// is decoded at most once per session.
    map_scripts: BTreeMap<u32, Option<Arc<Vec<u8>>>>,
    /// Character action scripts once the live action-data id is known:
    /// `(disk, action, member, nested script)`.
    ///
    /// Member 2/0 contains a Kods table for mode 2/4; member 5/4 is the direct
    /// mode C/D EVD. Keeping absent answers is important: a missing
    /// record stays missing on replay instead of being replaced by another
    /// entry from the entity archive.
    action_scripts: ActionScriptCache,
    /// `RCAD` facts per **model**, resolved at most once each.
    packages: BTreeMap<ModelKey, Option<PackageFacts>>,
    /// The modelling entry slot each model's `CharaAttrData` was read from,
    /// so the model chain at `<disk>#0.<slot>/1~0` is addressed without a
    /// second catalog walk.
    model_slots: BTreeMap<ModelKey, Option<u32>>,
    /// Decoded model chains, keyed by model. Read at most once each; the
    /// FSS tree, the `NDNC` tables and the `LCTP` emitters all come out of the
    /// same bytes.
    models: BTreeMap<ModelKey, Option<Vec<u8>>>,
    /// Where each model chain was read from, for the ones a state may name.
    model_chain_keys: BTreeMap<ModelKey, lycoris_core::snapshot::disc::DiscKey>,
    tail_texture_layouts:
        BTreeMap<ModelKey, Option<Arc<lycoris_engine::tail_effects::TextureDatabaseLayout>>>,
    /// Attachment names on each selected actor model, decoded on first sampled material channel.
    model_material_indexes: BTreeMap<ModelKey, Option<actor_material_gap::ModelMaterialIndex>>,
    /// Which kind-0 entry each asked-for model resolved to, and its address.
    /// Reporting only; it is written wherever `model_slots` is.
    model_addresses: BTreeMap<ModelKey, (u32, String)>,

    datacenter: Option<lycoris_formats::datacenter::DataCenter>,
    /// Decoded parameter kind 5 (disc file 23), shared by script item queries.
    /// The outer option records whether loading was tried.
    item_parameters: Option<Option<Arc<[u8]>>>,
    /// Camp Tec OtherData (disc 5 index, disc 206 data), loaded on demand.
    technique_archive: Option<lycoris_formats::camp_technique::TechniqueArchive>,
    proper_names: proper_names::ProperNames,
    warp_source: Option<Option<warp_data::WarpSource>>,
    /// OtherData 5/member 1: 3 groups by 99 signed experience thresholds.
    /// The outer Option distinguishes not-yet-read from an authored absence.
    party_experience_thresholds: Option<Option<Arc<[i32]>>>,
    experience_growth: Option<Arc<[u8]>>,
    /// OtherData 7/member 1: one little-endian name-sort halfword per
    /// character id, likewise cached including absence.
    party_name_sort: Option<Option<Arc<[u16]>>>,
    camp_item_sort_keys: Option<Option<Arc<[u16]>>>,
    /// One map's slot-5 landscape, decoded at most once each.
    map_exits: BTreeMap<u32, Vec<lycoris_engine::field_transition::ExitRecord>>,
    landscapes: BTreeMap<u32, Option<LandscapeCache>>,
    map_ground: BTreeMap<u32, fall_ground::PreparedMetadata>,
    /// What preparing a trigger-map row's launching map cost and reported
    /// (`EventAssets::trigger_map_entry`). Host accounting only; no Run reads
    /// it.
    trigger_map_prewarm: PrewarmReport,

    scene_cameras: BTreeMap<u32, Arc<SceneCameraTable>>,

    map_rails: BTreeMap<u32, Option<MapRailCache>>,
    map_particles: BTreeMap<u32, Option<Arc<lycoris_engine::world::MapParticlePack>>>,
    /// Map scene packages (attachment 3) for occluders, per map.
    map_scene_packages: BTreeMap<u32, Option<Arc<Vec<u8>>>>,
    /// The auto-focus depth query's decoded meshes, per package.
    depth_models: BTreeMap<
        lycoris_engine::world::auto_focus::depth::DepthSource,
        Option<Arc<lycoris_engine::world::auto_focus::depth::DepthModel>>,
    >,
    /// The last four distinct maps `prepare_map_load` was asked for: the
    /// engine's four background slots re-request exactly these every Run.
    resident_maps: Vec<u32>,
    map_particle_sampler: Option<map_particles::Sampler>,
    background_node_sampler: Option<map_particles::Sampler>,
    map_winds: BTreeMap<u32, Option<Arc<lycoris_engine::world::world_wind::MapWindPack>>>,
    map_wind_sampler: Option<map_particles::Sampler>,
    map_object_displays: BTreeMap<u32, Option<Arc<lycoris_engine::world::map_display::Pack>>>,
    map_object_animations:
        BTreeMap<u32, Option<Arc<lycoris_engine::world::map_object_animation::Pack>>>,
    /// Prepared actual SAF kind-10 controllers for selector-14 queries.
    map_animation_sections: BTreeMap<u32, Option<map_object_animation::Sections>>,

    map_fog_colours: BTreeMap<u32, Option<fog::PreparedFogColour>>,
    map_rbad: BTreeMap<u32, lycoris_engine::world::background_global::PreparedRbad>,
    map_phase_consumers: BTreeMap<u32, Arc<background_globals::PhaseConsumers>>,
    map_vibration: BTreeMap<u32, lycoris_engine::world::vibration::PreparedVibMember>,
    map_sound: BTreeMap<u32, lycoris_engine::world::audio::MapSoundBank>,

    actor_particles: BTreeMap<
        actor_particles::ActorPackKey,
        Option<Arc<lycoris_engine::world::MapParticlePack>>,
    >,

    actor_node_trees: BTreeMap<
        actor_particles::ActorPackKey,
        Option<Arc<lycoris_engine::particles::tree::Hierarchy>>,
    >,
    /// Each model's world-list nodes; an unreadable tree is kept as none.
    actor_dynamics_worlds:
        BTreeMap<ModelKey, Option<Arc<lycoris_engine::dynamics::tables::WorldNodes>>>,
    /// The head-look and collision half of the same `RCAD` block.
    look: BTreeMap<ModelKey, Option<LookFacts>>,

    camera_walks: BTreeMap<ModelKey, Option<lycoris_engine::character_display::CharacterWalk>>,

    faces: BTreeMap<ModelKey, Option<FaceFacts>>,
    /// Decoded `RMF1` containers, keyed by [`RmfKey`]. Each is read once.
    rmf: BTreeMap<RmfKey, Option<Arc<[u8]>>>,

    font: Option<lycoris_engine::message::FontMetrics>,
    /// Kind-3 dialogue voice body lengths, resolved at most once each.
    voices: VoiceLengths,
    /// Primary spoken source selected before session start; ordinary dialogue
    /// waits use its duration. It never changes active scripts/text/lip data.
    voices_primary: Option<voice_source::SecondaryVoiceSource>,
    /// Which speakers' lines `voices_primary` answers for; the rest stay
    /// with the game's own source.
    voice_plan: lycoris_formats::voice_cast::VoicePlan,
    /// The recording tracks' other-language source, opened read-only as a
    /// folder or an ISO. `None` — the default — makes
    /// [`EventAssets::voice_length_secondary`] answer `Ok(None)` for every
    /// alias, which is the tracks being off.
    voices_secondary: Option<voice_source::SecondaryVoiceSource>,
    /// Each recording track's plan; `None` for a track that is off.
    recording_plans: [Option<lycoris_formats::voice_cast::VoicePlan>; RECORDING_LANES],
    build: GameBuild,
    /// Counters the report prints, so an unresolved lookup is visible even
    /// though the session already diagnoses it.
    event_script_hits: u64,
    event_script_misses: u64,
    map_script_hits: u64,
    map_script_misses: u64,
    chara_put_groups: Option<Arc<[u8]>>,
    person_schedule_assets: Option<Arc<lycoris_engine::person::ScheduleAssets>>,
    person_misses: u64,
    package_hits: u64,
    package_misses: u64,
    look_hits: u64,
    look_misses: u64,
    packet_hits: u64,
    packet_misses: u64,
    clip_misses: u64,
    clip_hits: u64,
    ground_hits: u64,
    ground_misses: u64,
    cross_hits: u64,
    cross_misses: u64,
    landscape_maps: u64,
    landscape_absent: u64,
    landscape_groups: u64,
    /// Maps whose scene chain declared at least one FSS camera node.
    camera_lens_maps: u64,

    camera_lens_misses: u64,

    camera_lens_hits: u64,
    rig_hits: u64,
    rig_misses: u64,
    rig_managers: u64,
    pack_hits: u64,
    pack_misses: u64,
    pack_emitters: u64,
    pack_refused: u64,
    poses_sampled: u64,
    poses_blended: u64,
    ez_hits: u64,
    ez_misses: u64,
}

/// Cache work performed before the first Run, using only the static manifest.
/// Missing optional data keeps the same `None` answer the runtime would see.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PrewarmReport {
    pub packages: usize,
    pub models: usize,
    pub landscapes: usize,
    pub map_scripts: usize,

    pub scene_cameras: usize,
    pub notes: Vec<String>,
}

impl PrewarmReport {
    /// Combine preparation performed during discovery and after its manifest
    /// closes. Cached work contributes zero, so each decoded answer is counted
    /// once while every unavailable/error note remains visible.
    pub fn merge(&mut self, other: Self) {
        self.packages += other.packages;
        self.models += other.models;
        self.landscapes += other.landscapes;
        self.map_scripts += other.map_scripts;
        self.scene_cameras += other.scene_cameras;
        self.notes.extend(other.notes);
    }
}

impl SourceAssets {
    pub fn prepare_packing_file(&mut self, file: u16) -> io::Result<Option<Arc<[u8]>>> {
        if file == 0 {
            return Ok(None);
        }
        if let Some(bytes) = self.prepared_packing_files.get(&file) {
            return Ok(Some(Arc::clone(bytes)));
        }
        let disk = DiskIndex(2425 + u32::from(file));
        let length = match self.source.size(disk) {
            Ok(0) => return Ok(None),
            Ok(length) => length,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if length > DEFAULT_READ_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "packing file exceeds source read limit",
            ));
        }
        let bytes: Arc<[u8]> = self.source.read_range(disk, 0, length)?.into();
        if bytes.len() as u64 != length {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "packing file source read was short",
            ));
        }
        lycoris_core::snapshot::disc::note(
            &bytes,
            lycoris_core::snapshot::disc::DiscKey::Range {
                disk: disk.0,
                offset: 0,
                length,
            },
        );
        // Provider cache lifetime is separate from the eight live rows.
        // The row and checkpoint retain their Arc when this cache evicts it.
        if self.prepared_packing_files.len() >= 8 {
            if let Some(oldest) = self.prepared_packing_files.keys().next().copied() {
                self.prepared_packing_files.remove(&oldest);
            }
        }
        self.prepared_packing_files.insert(file, Arc::clone(&bytes));
        Ok(Some(bytes))
    }

    /// Pure Run-side lookup. None means this file has not been prepared.
    #[must_use]
    pub fn cached_packing_file(&self, file: u16) -> Option<Arc<[u8]>> {
        self.prepared_packing_files.get(&file).cloned()
    }

    /// Synchronize the data-center rows after a command or checkpoint
    /// restore. Cached character decodes made under an older row selection
    /// cannot be reused for a later character creation.
    pub fn sync_packing_files(
        &mut self,
        files: &lycoris_engine::world::packing_files::PackingFiles,
    ) {
        if self.packing_files.same_selection(files) {
            return;
        }
        self.packing_files = files.clone();
        self.clips.clear();
        self.retained_clips.clear();
        self.animation_scripts.clear();
        self.action_scripts.clear();
        self.packages.clear();
        self.model_slots.clear();
        self.models.clear();
        self.model_chain_keys.clear();
        self.tail_texture_layouts.clear();
        self.model_material_indexes.clear();
        self.model_addresses.clear();
        self.look.clear();
        self.camera_walks.clear();
        self.faces.clear();
        self.actor_particles.clear();
        self.actor_node_trees.clear();
        self.actor_dynamics_worlds.clear();
        self.rmf.retain(|key, _| key.0 != 1);
        self.parsed_clip_bytes = 0;
        self.parsed_clip_count = 0;
    }

    /// [`Self::read_character_vfs`] through the kept datacenter.
    fn read_character(&mut self, address: &vfs::Address) -> io::Result<Vec<u8>> {
        self.read_character_keyed(address).map(|(bytes, _)| bytes)
    }

    /// [`Self::read_character`], with the packing member the bytes were read
    /// from as [`Self::read_character_vfs_keyed`] gives it.
    fn read_character_keyed(
        &mut self,
        address: &vfs::Address,
    ) -> io::Result<(
        Vec<u8>,
        Option<Option<lycoris_core::snapshot::disc::DiscKey>>,
    )> {
        let mut reader = match self.datacenter.take() {
            Some(center) => vfs::Vfs::with_center(self.source.as_ref(), DECODE_LIMIT, center),
            None => vfs::Vfs::new(self.source.as_ref(), DECODE_LIMIT),
        };
        let read = Self::read_character_vfs_keyed(&self.packing_files, &mut reader, address);
        self.datacenter = reader.into_center();
        read
    }

    /// Character data read from the disc alone, whatever packing files are
    /// loaded.
    fn read_character_disc(&mut self, address: &vfs::Address) -> io::Result<Vec<u8>> {
        let mut reader = match self.datacenter.take() {
            Some(center) => vfs::Vfs::with_center(self.source.as_ref(), DECODE_LIMIT, center),
            None => vfs::Vfs::new(self.source.as_ref(), DECODE_LIMIT),
        };
        let read = reader.read(address);
        self.datacenter = reader.into_center();
        read
    }

    fn read_character_vfs(
        files: &lycoris_engine::world::packing_files::PackingFiles,
        reader: &mut vfs::Vfs<'_>,
        address: &vfs::Address,
    ) -> io::Result<Vec<u8>> {
        Self::read_character_vfs_keyed(files, reader, address).map(|(bytes, _)| bytes)
    }

    /// [`Self::read_character_vfs`], with the packing member the bytes were
    /// read from (`Some`, holding its disc key if it has one) when a packing
    /// row supplied them.
    fn read_character_vfs_keyed(
        files: &lycoris_engine::world::packing_files::PackingFiles,
        reader: &mut vfs::Vfs<'_>,
        address: &vfs::Address,
    ) -> io::Result<(
        Vec<u8>,
        Option<Option<lycoris_core::snapshot::disc::DiscKey>>,
    )> {
        if let Some((kind, Some(entry))) = address.region
            && let Some(character) = lycoris_formats::datacenter::entity_for_disk(address.disk)
            && let (Ok(character), Ok(kind)) = (u16::try_from(character), u8::try_from(kind))
            && let Some(member) = files.character_member(character, kind, entry as u8)?
        {
            let key = lycoris_core::snapshot::disc::key_of(&member);
            return Ok((reader.read_prepared(address, member.to_vec())?, Some(key)));
        }
        Ok((reader.read(address)?, None))
    }

    fn message_container(
        &mut self,
        mode: lycoris_engine::message::AttachMode,
        file: i32,
        script: u32,
        map: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        use lycoris_engine::message::AttachMode;
        let key = match mode {
            AttachMode::ScriptMessages => (2u8, file, script),
            AttachMode::MapMessages => (3u8, map.unwrap_or_default() as i32, 0),
            AttachMode::None | AttachMode::CharacterActData => return Ok(None),
        };
        if !self.rmf.contains_key(&key) {
            let container = match mode {
                AttachMode::ScriptMessages => {
                    let high = file & 0x8000 != 0;
                    let number = (file & 0x7fff) as u32;
                    match event_file_record(self.source.as_ref(), high, number)? {
                        Some(record) => event_script_member(&record, script, 1)?,
                        None => None,
                    }
                }
                AttachMode::MapMessages => match map {
                    Some(map) => lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
                        self.source.as_ref(),
                        map,
                        DEFAULT_READ_LIMIT as usize,
                    )?
                    .and_then(|archive| archive.decode_attachment(6, DECODE_LIMIT).ok().flatten()),
                    None => None,
                },
                AttachMode::None | AttachMode::CharacterActData => None,
            };
            self.rmf.insert(key, container.map(Arc::from));
        }
        Ok(self.rmf.get(&key).cloned().flatten())
    }

    fn character_action_message_container(
        &mut self,
        character: u16,
        action: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let Some(file) =
            lycoris_engine::placement::character_file(u32::from(character), self.build)
        else {
            return Ok(None);
        };
        let key = (1u8, file.disk.0 as i32, u32::from(action));
        if !self.rmf.contains_key(&key) {
            let address = format!("{}#7.{action}", file.disk.0).parse::<vfs::Address>()?;
            let source = self.source.as_ref();
            let mut reader = match self.datacenter.take() {
                Some(center) => vfs::Vfs::with_center(source, DECODE_LIMIT, center),
                None => vfs::Vfs::new(source, DECODE_LIMIT),
            };
            let bytes = Self::read_character_vfs(&self.packing_files, &mut reader, &address);
            self.datacenter = reader.into_center();
            let resolved = match bytes {
                Ok(bytes) if bytes.is_empty() => None,
                Ok(bytes) => kods_member_slice(&bytes, 1)?.map(|member| Arc::from(member)),
                Err(error)
                    if error.kind() == io::ErrorKind::InvalidInput
                        && matches!(
                            error.to_string().as_str(),
                            "missing datacenter region"
                                | "missing datacenter entry"
                                | "missing internal Kods slot"
                        ) =>
                {
                    None
                }
                Err(error) => return Err(error),
            };
            self.rmf.insert(key, resolved);
        }
        Ok(self.rmf.get(&key).cloned().flatten())
    }

    /// Populate the immutable package/model/map caches for discovered literal
    /// references. No script executes and no actor, pose or RNG is advanced.
    ///
    /// Animation dependency words do not carry a resolved disk/set/index, so
    /// they cannot safely select a clip here. Those remain with the runtime.
    /// Cancellation is checked between bounded source reads/decodes. Errors
    /// are reported without replacing a runtime answer with a guessed value.
    pub fn prewarm(
        &mut self,
        dependencies: &lycoris_engine::session::Dependencies,
        cancelled: impl FnMut() -> bool,
    ) -> io::Result<PrewarmReport> {
        let reader = if self.preparation_batch {
            lycoris_assets::map_archive::PreparedMapArchive::load_in_session
        } else {
            lycoris_assets::map_archive::PreparedMapArchive::load
        };
        self.prewarm_with_map_reader(dependencies, cancelled, reader)
    }

    fn prewarm_with_map_reader(
        &mut self,
        dependencies: &lycoris_engine::session::Dependencies,
        mut cancelled: impl FnMut() -> bool,
        read_archive: fn(
            &dyn AssetSource,
            u32,
            usize,
        )
            -> io::Result<Option<lycoris_assets::map_archive::PreparedMapArchive>>,
    ) -> io::Result<PrewarmReport> {
        let mut report = PrewarmReport::default();

        let _ = self.basic_font();
        let disks: std::collections::BTreeSet<_> = dependencies
            .characters
            .iter()
            .filter_map(|reference| reference.disk)
            .collect();
        for disk in disks {
            if cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "provider preparation cancelled",
                ));
            }
            if !self.packages.contains_key(&(disk.0, None)) {
                match self.package_facts(disk) {
                    Ok(Some(_)) => report.packages += 1,
                    Ok(None) => report
                        .notes
                        .push(format!("package {} has no modelling facts", disk.0)),
                    Err(error) => report.notes.push(format!("package {}: {error}", disk.0)),
                }
            }
            if cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "provider preparation cancelled",
                ));
            }
            if !self.models.contains_key(&(disk.0, None)) {
                match self.model_chain(disk) {
                    Ok(Some(_)) => report.models += 1,
                    Ok(None) => report
                        .notes
                        .push(format!("package {} has no model chain", disk.0)),
                    Err(error) => report.notes.push(format!("model {}: {error}", disk.0)),
                }
            }
        }
        let maps: std::collections::BTreeSet<_> = dependencies
            .maps
            .iter()
            .map(|reference| reference.value)
            .collect();
        for map in maps {
            let needs_landscape = !self.landscapes.contains_key(&map);
            let needs_scripts = !self.map_scripts.contains_key(&map);
            let needs_particles = !self.map_particles.contains_key(&map);
            match self.prepare_map_archive(map, &mut cancelled, read_archive) {
                Ok(prepared) => report.merge(prepared),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
                Err(error) => {
                    if needs_landscape {
                        report.notes.push(format!("map {map} landscape: {error}"));
                    }
                    if needs_scripts {
                        report
                            .notes
                            .push(format!("map {map} script table: {error}"));
                    }
                    if needs_particles {
                        report.notes.push(format!("map {map} particles: {error}"));
                    }
                }
            }
        }
        Ok(report)
    }

    /// Prepare map answers on discovery's first script-table miss. Once
    /// the table has an answer (including None), nested script lookups must
    /// not retry an independently malformed landscape. Ordinary prewarm can
    /// still attempt that uncached landscape under its existing error policy.
    /// Ordinary `prewarm` always checks all three caches, even when this helper
    /// already has a script answer. Particle packages retain their exact source
    /// bytes for material publication; the containing archive does not survive.
    pub fn prepare_map_for_script(
        &mut self,
        map: u32,
        mut cancelled: impl FnMut() -> bool,
    ) -> io::Result<PrewarmReport> {
        if cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "provider preparation cancelled",
            ));
        }
        if self.map_scripts.contains_key(&map) {
            return Ok(PrewarmReport::default());
        }
        self.prepare_map(map, &mut cancelled)
    }

    fn prepare_map(
        &mut self,
        map: u32,
        cancelled: &mut impl FnMut() -> bool,
    ) -> io::Result<PrewarmReport> {
        let reader = if self.preparation_batch {
            lycoris_assets::map_archive::PreparedMapArchive::load_in_session
        } else {
            lycoris_assets::map_archive::PreparedMapArchive::load
        };
        self.prepare_map_archive(map, cancelled, reader)
    }

    fn prepare_map_archive(
        &mut self,
        map: u32,
        cancelled: &mut impl FnMut() -> bool,
        read_archive: fn(
            &dyn AssetSource,
            u32,
            usize,
        )
            -> io::Result<Option<lycoris_assets::map_archive::PreparedMapArchive>>,
    ) -> io::Result<PrewarmReport> {
        if cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "provider preparation cancelled",
            ));
        }
        if self.map_bundle_ready(map) {
            return Ok(PrewarmReport::default());
        }
        let archive = read_archive(self.source.as_ref(), map, DEFAULT_READ_LIMIT as usize)?;
        let (bundle, report) = map_preparation::PreparedMapBundle::prepare_missing(
            self,
            map,
            archive.as_ref(),
            cancelled,
        )?;
        bundle.install(self)?;
        Ok(report)
    }

    fn map_bundle_ready(&self, map: u32) -> bool {
        self.map_rails.contains_key(&map)
            && self.map_exits.contains_key(&map)
            && self.map_scripts.contains_key(&map)
            && self.landscapes.contains_key(&map)
            && self.map_ground.contains_key(&map)
            && self.scene_cameras.contains_key(&map)
            && self.map_particles.contains_key(&map)
            && self.map_winds.contains_key(&map)
            && self.map_object_displays.contains_key(&map)
            && self.map_object_animations.contains_key(&map)
            && self.map_animation_sections.contains_key(&map)
            && self.map_fog_colours.contains_key(&map)
            && self.map_rbad.contains_key(&map)
            && self.map_phase_consumers.contains_key(&map)
            && self.map_vibration.contains_key(&map)
            && self.map_sound.contains_key(&map)
            && self
                .landscapes
                .get(&map)
                .and_then(Option::as_ref)
                .is_none_or(|cache| cache.field_prepared)
    }

    pub fn attach_preparation(
        &mut self,
        service: Arc<preparation_service::Service>,
    ) -> io::Result<()> {
        let revision = self
            .source_revision
            .as_deref()
            .ok_or_else(|| io::Error::other("preparation needs a source revision"))?;
        let client = service.client(revision);
        self.preparation_client = Some(client);
        Ok(())
    }

    /// Passive adjacency from prepared source data. Missing landscape knowledge
    /// keeps rows in the list. Refusal scripts and current flags never blacklist maps.
    pub fn prepared_adjacent_map_candidates(&self, map: u32) -> Vec<u32> {
        let Some(exits) = self.map_exits.get(&map) else {
            return Vec::new();
        };
        let contacts = self
            .landscapes
            .get(&map)
            .and_then(Option::as_ref)
            .map(|cache| cache.exit_contacts);
        let mut candidates = Vec::new();
        for (index, exit) in exits.iter().enumerate() {
            let destination = u32::from(exit.destination);
            if destination != 0
                && destination < 1000
                && lycoris_engine::field_transition::preload_exclusion(exits, index, contacts)
                    .is_none()
                && !candidates.contains(&destination)
            {
                candidates.push(destination);
            }
        }
        candidates
    }

    fn retain_live_map_caches(&mut self, live: &[u32]) {
        macro_rules! retain { ($($field:ident),*) => { $( self.$field.retain(|map, _| live.contains(map)); )* }; }
        retain!(
            map_scripts,
            landscapes,
            map_ground,
            scene_cameras,
            map_particles,
            map_winds,
            map_object_displays,
            map_object_animations,
            map_animation_sections,
            map_fog_colours,
            map_rbad,
            map_phase_consumers,
            map_vibration,
            map_sound,
            map_rails,
            map_exits
        );
        self.resident_maps = live.to_vec();
    }

    fn cache_map_particles(
        &mut self,
        map: u32,
        pack: Option<Arc<lycoris_engine::world::MapParticlePack>>,
    ) {
        map_particles::cache(&mut self.map_particles, map, pack, &self.resident_maps);
    }

    fn decode_map_particles(
        archive: &lycoris_assets::map_archive::PreparedMapArchive,
    ) -> io::Result<Option<Arc<lycoris_engine::world::MapParticlePack>>> {
        let Some(package) = archive.decode_attachment(3, 32 * 1024 * 1024)? else {
            return Ok(None);
        };
        Self::decode_map_particle_parts(
            archive.map,
            format!("{}/3~0", archive.file.disk.0),
            package,
            archive.decode_animation(32 * 1024 * 1024)?,
        )
    }

    fn decode_map_particle_parts(
        map: u32,
        address: String,
        package: Vec<u8>,
        saf: Option<Vec<u8>>,
    ) -> io::Result<Option<Arc<lycoris_engine::world::MapParticlePack>>> {
        let Some(pack) = map_particles::decode(map, address, package)? else {
            return Ok(None);
        };
        // The package is the map archive's attachment 3, decoded.
        lycoris_core::snapshot::disc::note(
            &pack.package,
            lycoris_core::snapshot::disc::DiscKey::MapAttachment { map, attachment: 3 },
        );
        let mut pack = Arc::try_unwrap(pack)
            .map_err(|_| io::Error::other("new map particle package unexpectedly shared"))?;
        pack.animation = saf
            .map(|bytes| map_particles::prepare_animation(&pack, bytes))
            .transpose()?
            .flatten();
        if pack.retained_bytes() > 64 * 1024 * 1024 {
            return Err(io::Error::other("map particle scene and SAF exceed 64 MiB"));
        }
        Ok(Some(Arc::new(pack)))
    }

    /// Open a game path read-only and build a provider over it, reporting the
    /// identified build and the source revision the caller stamps into a
    /// [`lycoris_engine::session::PreparedIdentity`].
    ///
    /// This is the whole of what a caller needs to reach one session's assets:
    /// the two binaries call it identically, so neither can drift into its own
    /// idea of what the source answers.
    pub fn open(path: &Path) -> io::Result<(Self, GameBuild, String)> {
        let source = open_source(path, DEFAULT_READ_LIMIT)?;
        let revision = source.revision().map(|revision| format!("{revision:?}"))?;
        let build = lycoris_formats::build::identify(source.as_ref())
            .map(|identity| identity.build)
            .unwrap_or(GameBuild::Unknown);
        let mut assets = Self::new(source, build)?;
        assets.source_revision = Some(revision.clone());
        assets.bgm_factory = bgm_work::BgmSourceFactory::for_game(build);
        assets.host_aa_identity = native_visual::qualify(path, &assets, build)?;
        assets.persistence_identity = assets
            .host_aa_identity
            .map(|_| lycoris_engine::world::global_visual::ORDINARY_USA_PERSISTENCE);
        Ok((assets, build, revision))
    }

    /// Group startup discovery and prewarm under one source revision. The
    /// provider is consumed so caches from a failed post-read validation can
    /// never escape to a caller. Individual archive bounds, decoding and
    /// cancellation checks still run; only repeated whole-source scans merge.
    /// Standalone map preparation keeps its per-archive validation boundary.
    pub fn prepare_batch<T>(
        mut self,
        prepare: impl FnOnce(&mut Self) -> io::Result<T>,
    ) -> io::Result<(Self, T)> {
        let revision = self.source.revision()?;
        if self
            .source_revision
            .as_ref()
            .is_some_and(|identity| *identity != format!("{revision:?}"))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "source changed before startup preparation; reopen and prepare again",
            ));
        }
        self.preparation_batch = true;
        let prepared = prepare(&mut self)?;
        self.preparation_batch = false;
        self.source.validate_revision(&revision)?;
        Ok((self, prepared))
    }

    /// A path- and timestamp-independent identity sampled from immutable files
    /// common to ISO and extracted-folder sources. Disk 27 is the build identity
    /// overlay; disk 5 is the data-center table that addresses the game's
    /// indexed payloads. This is deliberately not a full-disc hash: the final
    /// target digest is what covers all state-relevant input.
    pub fn portable_source_fingerprint(&self) -> io::Result<String> {
        const SAMPLE_LIMIT: u64 = 32 * 1024 * 1024;
        const SAMPLE_FILES: [DiskIndex; 2] = [DiskIndex(5), DiskIndex(27)];

        let mut hasher = Digest::new();
        hasher.update(b"lycoris-source-sample-v2\0");
        for index in SAMPLE_FILES {
            let bytes = self.source.size(index)?;
            if bytes > SAMPLE_LIMIT {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "portable source fingerprint file {} exceeds its {}-byte sample limit",
                        index.0, SAMPLE_LIMIT
                    ),
                ));
            }
            let payload = self.source.read_range(index, 0, bytes)?;
            hasher.update(&index.0.to_le_bytes());
            hasher.update(&bytes.to_le_bytes());
            hasher.update(&payload);
        }
        Ok(format!("sample-v2:{}", hasher.finish_hex()))
    }

    /// Attach the recording tracks: the other release, as a folder or an
    /// ISO, read-only, and each track's plan (`None` for a track that is off).
    ///
    /// The tracks' spoken banks take the other source or the game's own as
    /// each plan says, and [`EventAssets::voice_length_secondary`] answers the
    /// longest take among them — the figure Wait for All Voices holds a page
    /// against. An event's scripts, packages, clips, poses, packets and
    /// first-lane voices all still come from the primary source.
    ///
    /// Returns the source's one-sentence description for the report.
    pub fn attach_recording_voices(
        &mut self,
        path: &Path,
        plans: &[Option<lycoris_formats::voice_cast::VoicePlan>; RECORDING_LANES],
    ) -> io::Result<String> {
        let source = voice_source::SecondaryVoiceSource::open(path)?;
        let describe = source.describe();
        self.voices_secondary = Some(source);
        self.recording_plans.clone_from(plans);
        Ok(describe)
    }

    /// Which recording tracks are on.
    fn recording_lanes(&self) -> [bool; RECORDING_LANES] {
        if self.voices_secondary.is_none() {
            return [false; RECORDING_LANES];
        }
        self.recording_plans.each_ref().map(Option::is_some)
    }

    /// Attach a preflight-validated primary spoken source. Primary dialogue
    /// duration follows this source without enabling the recording dual wait.
    pub fn attach_primary_voice_source(
        &mut self,
        path: &Path,
        plan: &lycoris_formats::voice_cast::VoicePlan,
    ) -> io::Result<()> {
        self.voices_primary = Some(voice_source::SecondaryVoiceSource::open(path)?);
        self.voice_plan.clone_from(plan);
        Ok(())
    }

    /// Whether a second voice source is attached.
    #[must_use]
    pub fn has_second_voice_source(&self) -> bool {
        self.voices_secondary.is_some()
    }

    /// `(resolved, unresolved, bytes)` for the second voice source.
    #[must_use]
    pub fn second_voice_counts(&self) -> (u64, u64, u64) {
        self.voices_secondary.as_ref().map_or((0, 0, 0), |source| {
            (source.hits(), source.misses(), source.bytes_read())
        })
    }

    fn other_data_blob(&self, id: usize) -> io::Result<Option<Vec<u8>>> {
        let index_disk = DiskIndex(5);
        let index = self
            .source
            .read_range(index_disk, 0, self.source.size(index_disk)?)?;
        let root = Kods::parse(&index, 0)?;
        let Some(directory_at) = root.internal_address(25)? else {
            return Ok(None);
        };
        let directory = Kods::parse(&index, directory_at)?;
        let data_disk = DiskIndex(206);
        let Some(span) = directory.external_span(id, self.source.size(data_disk)?)? else {
            return Ok(None);
        };
        let data = self
            .source
            .read_range(data_disk, span.start, span.end - span.start)?;
        Ok(Some(data))
    }

    fn other_data_member(&self, id: usize, member: usize) -> io::Result<Option<Vec<u8>>> {
        let Some(data) = self.other_data_blob(id)? else {
            return Ok(None);
        };
        let table = Kods::parse(&data, 0)?;
        let Some(slice) = table
            .internal_slices()?
            .into_iter()
            .find(|slice| slice.slot == member)
        else {
            return Ok(None);
        };
        Ok(data
            .get(slice.offset..slice.offset.saturating_add(slice.bytes))
            .map(<[u8]>::to_vec))
    }

    fn load_party_experience_thresholds(&mut self) -> io::Result<Option<Arc<[i32]>>> {
        if self.party_experience_thresholds.is_none() {
            let parsed = self.other_data_member(5, 1)?.map(|bytes| {
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|word| i32::from_le_bytes([word[0], word[1], word[2], word[3]]))
                    .collect::<Arc<[i32]>>()
            });
            if parsed.as_ref().is_some_and(|table| table.len() != 3 * 99) {
                return Err(invalid(
                    "OtherData 5/member 1 is not a 3-by-99 i32 table".into(),
                ));
            }
            self.party_experience_thresholds = Some(parsed);
        }
        Ok(self
            .party_experience_thresholds
            .as_ref()
            .and_then(Option::as_ref)
            .cloned())
    }

    fn load_party_name_sort(&mut self) -> io::Result<Option<Arc<[u16]>>> {
        if self.party_name_sort.is_none() {
            let parsed = self.other_data_member(7, 1)?.map(|bytes| {
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|word| u16::from_le_bytes([word[0], word[1]]))
                    .collect::<Arc<[u16]>>()
            });
            if parsed.as_ref().is_some_and(|table| table.len() != 306) {
                return Err(invalid(
                    "OtherData 7/member 1 is not a 306-entry u16 table".into(),
                ));
            }
            self.party_name_sort = Some(parsed);
        }
        Ok(self
            .party_name_sort
            .as_ref()
            .and_then(Option::as_ref)
            .cloned())
    }

    fn load_camp_item_sort_keys(&mut self) -> io::Result<Option<Arc<[u16]>>> {
        if self.camp_item_sort_keys.is_none() {
            let parsed = self.other_data_member(1, 9)?.map(|bytes| {
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|word| u16::from_le_bytes([word[0], word[1]]))
                    .collect::<Arc<[u16]>>()
            });
            if parsed.as_ref().is_some_and(|keys| keys.is_empty()) {
                return Err(invalid(
                    "OtherData 1/member 9 item sort table is empty".into(),
                ));
            }
            self.camp_item_sort_keys = Some(parsed);
        }
        Ok(self
            .camp_item_sort_keys
            .as_ref()
            .and_then(Option::as_ref)
            .cloned())
    }

    /// A provider over an already-opened source.
    pub fn new(source: Box<dyn AssetSource>, build: GameBuild) -> io::Result<Self> {
        Self::new_with_parsed_clip_budget(source, build, PARSED_CLIP_CACHE_BYTES)
    }

    /// Construct with a smaller optional parsed-animation cache allowance.
    /// Zero retains ordinary parse-and-sample behavior. The hard session cap
    /// applies even when the caller requests a larger allowance.
    pub fn new_with_parsed_clip_budget(
        source: Box<dyn AssetSource>,
        build: GameBuild,
        parsed_clip_budget: usize,
    ) -> io::Result<Self> {
        let proper_names = proper_names::ProperNames::load(source.as_ref(), build)?;
        Ok(Self {
            files: EventFiles::load(source.as_ref())?,
            admitted_events: BTreeSet::new(),
            pending_visual_maps: Vec::new(),
            source,
            message_index_metadata: None,
            prepared_packing_files: BTreeMap::new(),
            disc_reads: std::collections::HashMap::new(),
            packing_files: lycoris_engine::world::packing_files::PackingFiles::default(),
            source_revision: None,
            persistence_identity: None,
            host_aa_identity: None,
            combat_source: combat_source::Cache::default(),
            sound_banks: combat_sound::Cache::default(),
            native_sound_banks: native_sound_banks::Cache::default(),
            battle_face_icons_digest: None,
            bgm_factory: None,
            preparation_client: None,
            preparation_interests: Vec::new(),
            preparation_displayed: None,
            preparation_confirmed: None,
            preparation_held: false,
            preparation_adjacency: None,
            preparation_batch: false,
            clips: BTreeMap::new(),
            retained_clips: retained_clips::RetainedClips::default(),
            active_retained_clip: None,
            animation_scripts: BTreeMap::new(),
            field_motion: field_motion::Cache::default(),
            parsed_clip_budget: parsed_clip_budget.min(PARSED_CLIP_CACHE_BYTES),
            parsed_clip_bytes: 0,
            parsed_clip_count: 0,
            parsed_clip_fallbacks: 0,
            parsed_clip_allocation_refusals: 0,
            map_scripts: BTreeMap::new(),
            action_scripts: BTreeMap::new(),
            packages: BTreeMap::new(),
            model_addresses: BTreeMap::new(),
            model_slots: BTreeMap::new(),
            models: BTreeMap::new(),
            model_chain_keys: BTreeMap::new(),
            tail_texture_layouts: BTreeMap::new(),
            model_material_indexes: BTreeMap::new(),
            datacenter: None,
            item_parameters: None,
            technique_archive: None,
            proper_names,
            warp_source: None,
            party_experience_thresholds: None,
            experience_growth: None,
            party_name_sort: None,
            camp_item_sort_keys: None,
            map_exits: BTreeMap::new(),
            landscapes: BTreeMap::new(),
            map_ground: BTreeMap::new(),
            trigger_map_prewarm: PrewarmReport::default(),
            scene_cameras: BTreeMap::new(),
            map_rails: BTreeMap::new(),
            map_particles: BTreeMap::new(),
            map_scene_packages: BTreeMap::new(),
            depth_models: BTreeMap::new(),
            resident_maps: Vec::new(),
            map_particle_sampler: None,
            background_node_sampler: None,
            map_winds: BTreeMap::new(),
            map_wind_sampler: None,
            map_object_displays: BTreeMap::new(),
            map_object_animations: BTreeMap::new(),
            map_animation_sections: BTreeMap::new(),
            map_fog_colours: BTreeMap::new(),
            map_rbad: BTreeMap::new(),
            map_phase_consumers: BTreeMap::new(),
            map_vibration: BTreeMap::new(),
            map_sound: BTreeMap::new(),
            actor_particles: BTreeMap::new(),
            actor_node_trees: BTreeMap::new(),
            actor_dynamics_worlds: BTreeMap::new(),
            look: BTreeMap::new(),
            camera_walks: BTreeMap::new(),
            faces: BTreeMap::new(),
            rmf: BTreeMap::new(),
            font: None,
            voices: VoiceLengths::new(),
            voices_primary: None,
            voice_plan: Default::default(),
            voices_secondary: None,
            recording_plans: Default::default(),
            build,
            event_script_hits: 0,
            event_script_misses: 0,
            map_script_hits: 0,
            map_script_misses: 0,
            chara_put_groups: None,
            person_schedule_assets: None,
            person_misses: 0,
            package_hits: 0,
            package_misses: 0,
            look_hits: 0,
            look_misses: 0,
            packet_hits: 0,
            packet_misses: 0,
            clip_misses: 0,
            clip_hits: 0,
            ground_hits: 0,
            ground_misses: 0,
            cross_hits: 0,
            cross_misses: 0,
            landscape_maps: 0,
            landscape_absent: 0,
            landscape_groups: 0,
            camera_lens_maps: 0,
            camera_lens_misses: 0,
            camera_lens_hits: 0,
            rig_hits: 0,
            rig_misses: 0,
            rig_managers: 0,
            pack_hits: 0,
            pack_misses: 0,
            pack_emitters: 0,
            pack_refused: 0,
            poses_sampled: 0,
            poses_blended: 0,
            ez_hits: 0,
            ez_misses: 0,
        })
    }

    /// Read the immutable title/session parameter inputs from the same source
    /// and revision as this provider. Only `open` can establish that identity;
    /// synthetic providers use `InitializerAssets::load` directly.
    pub fn session_initializer_assets(&self) -> io::Result<session_initializer::InitializerAssets> {
        let revision = self.source_revision.clone().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "source revision missing for session initializer",
            )
        })?;
        let validate = || -> io::Result<()> {
            let current = format!("{:?}", self.source.revision()?);
            if current != revision {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "source changed while preparing the session initializer",
                ));
            }
            Ok(())
        };
        validate()?;
        let assets = session_initializer::InitializerAssets::load(
            self.source.as_ref(),
            self.build,
            revision.clone(),
        )?;

        validate()?;
        Ok(assets)
    }

    fn clip(&mut self, address: ClipAddress) -> io::Result<Option<&mut ClipCache>> {
        let key = (address.disk.0, address.set, address.index);
        if self
            .active_retained_clip
            .as_ref()
            .is_some_and(|(active, _)| *active == key)
        {
            return Ok(self
                .active_retained_clip
                .as_mut()
                .and_then(|(_, cache)| cache.as_mut()));
        }
        if !self.clips.contains_key(&key) {
            let cache = self.load_clip(address)?;
            self.clips.insert(key, cache);
        }
        Ok(self.clips.get_mut(&key).and_then(Option::as_mut))
    }

    /// Reuse the existing sampler with kept bytes installed only for this
    /// synchronous call. A scoped override leaves the ordinary address cache
    /// untouched, including on io::Error. Taking only the cached value keeps
    /// map nodes and prepared scratch rather than reallocating on each Run.
    fn with_retained_clip<T>(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
        operation: impl FnOnce(&mut Self) -> io::Result<T>,
    ) -> io::Result<T> {
        let key = (address.disk.0, address.set, address.index);
        let held = self.retained_clips.intern(&source);
        let cache = match self.retained_clips.take(held, key) {
            Some(cache) => cache,
            None => match kods_member_slice(&source, address.member())? {
                Some(bytes) => self.decode_clip(bytes.to_vec())?,
                None => None,
            },
        };
        let previous = self.active_retained_clip.replace((key, cache));
        let result = operation(self);
        let (_, cache) = self
            .active_retained_clip
            .take()
            .expect("retained clip remains installed");
        self.active_retained_clip = previous;
        self.retained_clips.put(held, key, cache);
        result
    }

    /// The model chain at `<disk>#0.<slot>/1~0`
    /// (`lycoris_formats::catalog::PackageFacts`'s own address for it): the FSS
    /// tree, the `NDNC` modifier tables and every `LCTP` emitter live in these
    /// bytes, so one read answers both the dynamics and the particle hook.
    ///
    /// `slot` is the kind-0 entry `selector` names, so two models of one
    /// character are two chains rather than one shared chain.
    fn model_chain_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<&[u8]>> {
        let key: ModelKey = (disk.0, selector);
        if !self.models.contains_key(&key) {
            if !self.model_slots.contains_key(&key) {
                let _ = self.package_facts_for(disk, selector)?;
            }
            let text = self
                .model_slots
                .get(&key)
                .copied()
                .flatten()
                .map(|slot| format!("{}#0.{slot}/1~0", disk.0));
            let read = text
                .as_ref()
                .and_then(|text| text.parse().ok())
                .and_then(|address| self.read_character_keyed(&address).ok());
            use lycoris_core::snapshot::disc::DiscKey;
            // A chain a packing member supplied is named by that member; one
            // whose member has no name of its own gets none.
            let chain_key = match (&read, text) {
                (Some((_, None)), Some(address)) => Some(DiscKey::Character { address }),
                (Some((_, Some(Some(member)))), Some(address)) => Some(DiscKey::Vfs {
                    address,
                    member: Some(Box::new(member.clone())),
                }),
                _ => None,
            };
            match chain_key {
                Some(chain_key) => self.model_chain_keys.insert(key, chain_key),
                None => self.model_chain_keys.remove(&key),
            };
            self.models.insert(key, read.map(|(bytes, _)| bytes));
        }
        Ok(self.models.get(&key).and_then(Option::as_deref))
    }

    /// Where [`Self::model_chain_for`] read its chain from, when a state may
    /// name it.
    fn model_chain_key(
        &self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> Option<lycoris_core::snapshot::disc::DiscKey> {
        self.model_chain_keys.get(&(disk.0, selector)).cloned()
    }

    /// Read the exact selected FSS/FPS model chain for source accuracy
    /// probes. The normal provider caches this same chain for model owners.
    #[doc(hidden)]
    pub fn selected_model_chain_for_probe(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<&[u8]>> {
        self.model_chain_for(disk, selector)
    }
    fn model_material_index_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<&actor_material_gap::ModelMaterialIndex>> {
        let key = (disk.0, selector);
        if !self.model_material_indexes.contains_key(&key) {
            let decoded = self
                .model_chain_for(disk, selector)?
                .map(|bytes| actor_material_gap::ModelMaterialIndex::read(bytes, SEGMENT_LIMIT))
                .transpose()?;
            self.model_material_indexes.insert(key, decoded);
        }
        Ok(self
            .model_material_indexes
            .get(&key)
            .and_then(Option::as_ref))
    }

    /// [`Self::model_chain_for`] at the package's own default entry.
    fn model_chain(&mut self, disk: DiskIndex) -> io::Result<Option<&[u8]>> {
        self.model_chain_for(disk, None)
    }

    fn kind_zero_entry(
        source: &dyn AssetSource,
        centre: &mut lycoris_formats::datacenter::DataCenter,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> Option<usize> {
        let size = source.size(disk).ok()?;
        let entries = centre
            .regions_of_disk(disk, size)
            .ok()?
            .into_iter()
            .find(|region| region.kind == 0)?
            .entries;
        match selector {
            Some(selector) => entries
                .into_iter()
                .find(|entry| entry.slot == usize::from(selector) && entry.bytes != 0)
                .map(|entry| entry.slot),
            None => entries
                .into_iter()
                .find(|entry| entry.bytes != 0)
                .map(|entry| entry.slot),
        }
    }

    fn landscape(&mut self, map: u32) -> io::Result<Option<&mut LandscapeCache>> {
        if !self.landscapes.contains_key(&map) {
            let cache = self.load_landscape(map)?;
            self.cache_landscape(map, cache);
        }
        Ok(self.landscapes.get_mut(&map).and_then(Option::as_mut))
    }

    fn cache_landscape(&mut self, map: u32, cache: Option<LandscapeCache>) {
        match &cache {
            Some(cache) => {
                self.landscape_maps += 1;
                self.landscape_groups += cache.states.len() as u64;
            }
            None => self.landscape_absent += 1,
        }
        self.landscapes.insert(map, cache);
    }

    fn scene_camera_table(&mut self, map: u32) -> io::Result<Arc<SceneCameraTable>> {
        if let Some(table) = self.scene_cameras.get(&map) {
            return Ok(table.clone());
        }
        let table = Arc::new(self.load_scene_cameras(map)?);
        if table.entries.is_empty() {
            self.camera_lens_misses += 1;
        } else {
            self.camera_lens_maps += 1;
        }
        self.scene_cameras.insert(map, table.clone());
        Ok(table)
    }

    fn load_scene_cameras(&mut self, map: u32) -> io::Result<SceneCameraTable> {
        let Some(archive) = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            self.source.as_ref(),
            map,
            DEFAULT_READ_LIMIT as usize,
        )?
        else {
            return Ok(SceneCameraTable {
                animation_attaches: true,
                environment_colour: None,
                background_nodes: None,
                entries: Arc::new(Vec::new()),
                scene: Arc::from([]),
                animation: None,
            });
        };

        let Some(bytes) = archive.decode_attachment(3, DECODE_LIMIT)? else {
            return Ok(SceneCameraTable {
                animation_attaches: true,
                environment_colour: None,
                background_nodes: None,
                entries: Arc::new(Vec::new()),
                scene: Arc::from([]),
                animation: None,
            });
        };
        let animation_attaches = archive.animation_attaches(DECODE_LIMIT)?;
        let animation = archive
            .decode_animation(DECODE_LIMIT)?
            .map(Arc::<[u8]>::from);
        let scene = Arc::<[u8]>::from(bytes);
        let entries = Arc::new(Self::decode_scene_cameras(&scene, None, false, 0.0)?);
        let mut nodes = background_nodes::Nodes::prepare(&scene, animation.as_deref())?;
        if let Some(nodes) = &mut nodes {
            let terrain = match self.landscapes.get(&map).and_then(Option::as_ref) {
                Some(cache) => Some(cache.bytes.clone()),
                None => archive.decode_attachment(5, DECODE_LIMIT)?.map(Arc::new),
            };
            let terrain = terrain.as_deref().map(Vec::as_slice);
            // A tree that cannot be read leaves visibility writes as history.
            let tree = background_nodes::visibility_tree(&scene, terrain)
                .ok()
                .flatten();
            nodes.set_visibility_tree(tree.map(|prepared| Arc::clone(prepared.tree())));
        }
        Ok(SceneCameraTable {
            animation_attaches,
            environment_colour: fog::map_install_colour(Some(&scene))?,
            background_nodes: nodes,
            entries,
            scene,
            animation,
        })
    }

    /// Camera and name searches over one map's slot-3 tree, for
    /// [`EventAssets::camera_scene_names`]. The camera half is the bound camera
    /// table the tree's type-3 nodes already gave this provider; the target
    /// half is any node of that name, since the name search walks every node of
    /// a named tree rather than a camera's bound target. `None` is a map with
    /// no slot-3 tree, or cut 0, which never searches.
    fn scene_camera_names(
        table: &SceneCameraTable,
        name: lycoris_engine::world::camera::SceneCameraName,
    ) -> io::Result<Option<bool>> {
        let Some(base) =
            lycoris_assets::camera::requested_camera_name(u32::from(name.selector), name.cut)
        else {
            return Ok(None);
        };
        if table.scene.is_empty() {
            return Ok(None);
        }
        if !name.target {
            let named = table
                .entries
                .iter()
                .any(|entry| scene_camera_name_equals(&entry.name, &base));
            return Ok(Some(named));
        }
        let mut wanted = [0; CAMERA_NAME_BYTES];
        wanted[..base.len()].copy_from_slice(&base);
        wanted[base.len()..base.len() + 6].copy_from_slice(b"Target");
        let segments = chain::segments(&table.scene, SCENE_NODE_LIMIT)?;
        for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, SCENE_NODE_LIMIT, SCENE_NODE_LIMIT)?;
            // An unnamed tree answers every name with null.
            if tree.flags & 1 == 0 {
                continue;
            }
            let named = tree.nodes.iter().any(|node| {
                node.name.is_some_and(|source| {
                    let mut stored = [0; CAMERA_NAME_BYTES];
                    for (slot, byte) in stored.iter_mut().zip(source) {
                        *slot = *byte;
                    }
                    scene_camera_name_equals(&stored, &wanted)
                })
            });
            if named {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    /// The camera walk itself, over an already-decoded slot-3 scene chain.
    ///
    /// Split out so map preparation can perform it on the chain it has already
    /// decoded, without opening the archive a second time — and without the
    /// lazy path being the only one that can answer.
    fn decode_scene_cameras(
        bytes: &[u8],
        animation_bytes: Option<&[u8]>,
        poses: bool,
        frame: f32,
    ) -> io::Result<Vec<SceneCameraEntry>> {
        Self::decode_scene_cameras_with(bytes, animation_bytes, poses, frame, false)
    }

    /// `skip_once_only` leaves out the once-only entries (channel +0x0C,
    /// CONTROLLIST +3 bit 0x20), as the single-value store does once the
    /// controller's apply-once latch is set.
    fn decode_scene_cameras_with(
        bytes: &[u8],
        animation_bytes: Option<&[u8]>,
        poses: bool,
        frame: f32,
        skip_once_only: bool,
    ) -> io::Result<Vec<SceneCameraEntry>> {
        let segments = chain::segments(bytes, SCENE_NODE_LIMIT)?;
        let animation = animation_bytes
            .filter(|_| poses)
            .map(|bytes| fas::parse(bytes, SEGMENT_LIMIT, Limits::default()))
            .transpose()?
            .flatten();
        let sampled = animation
            .as_ref()
            .map(|animation| -> io::Result<_> {
                let mut pose = lycoris_assets::animation::Pose::prepare(animation)?;
                let mut scratch = Scratch::new();
                scratch.prepare(animation)?;
                lycoris_assets::animation::sample_into_with_entry_frames(
                    animation,
                    true,
                    &mut pose,
                    &mut scratch,
                    |track, channel| {
                        let once = animation.tracks[track].channels[channel].per_object_flag != 0;
                        (!(skip_once_only && once)).then_some(frame)
                    },
                )?;
                Ok(pose)
            })
            .transpose()?;
        let mut entries = Vec::new();
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, SCENE_NODE_LIMIT, SCENE_NODE_LIMIT)?;
            let bound = lycoris_assets::camera::bind(&tree, &segments, SCENE_NODE_LIMIT)?;
            if !poses {
                entries.try_reserve(bound.len()).map_err(io::Error::other)?;
                for camera in &bound {
                    let mut name = [0; CAMERA_NAME_BYTES];
                    if let Some(source) =
                        tree.nodes.get(camera.node_index).and_then(|node| node.name)
                    {
                        for (slot, byte) in name.iter_mut().zip(source) {
                            *slot = *byte;
                        }
                    }
                    entries.push(SceneCameraEntry {
                        name,
                        position: None,
                        local_object: None,
                        target_name: None,
                        target_position: None,
                        target_local_object: None,
                        has_target: camera.target_node.is_some(),
                        lens: lycoris_engine::camera_runtime::AuthoredLens {
                            angle_260: camera.record.angle_260,
                            field_274: camera.record.field_274,
                            use_offsets: camera.record.use_offsets,
                            offset_298: camera.record.offset_298,
                            offset_2a8: camera.record.offset_2a8,
                        },
                    });
                }
                continue;
            }
            let mut applied = lycoris_assets::complement::Snapshot::prepare(tree.nodes.len())?;
            let mut refused_nodes = vec![false; tree.nodes.len()];
            for (index, node) in tree.nodes.iter().enumerate() {
                let local = node.local_transform()?;
                applied.seed(
                    index,
                    lycoris_assets::complement::ComplementPoint {
                        position: local.position,
                        rotation: local.rotation,
                        scale: local.scale,
                    },
                );
            }
            if let (Some(animation), Some(pose)) = (&animation, &sampled) {
                let mut binding = lycoris_assets::complement::Binding::default();
                let mut cursor = 0;
                binding.rebind_with(animation.tracks.len(), |track| {
                    let wanted = animation.tracks[track].name_bytes();
                    let found = (0..tree.nodes.len())
                        .map(|offset| (cursor + offset) % tree.nodes.len())
                        .find(|&index| {
                            tree.nodes[index].name.is_some_and(|name| {
                                let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
                                &name[..end] == wanted
                            })
                        });
                    if let Some(index) = found {
                        cursor = index;
                    }
                    found
                })?;
                for refusal in pose.refusals() {
                    if let Some(node) = binding.node(refusal.track) {
                        refused_nodes[node] = true;
                    }
                }
                applied.apply_pose(&binding, pose);
            }
            let applied_channels = (0..tree.nodes.len())
                .map(|index| {
                    let point = applied.point(index).ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "prepared camera scene transform missing",
                        )
                    })?;
                    Ok(lycoris_formats::ssf::TransformChannels {
                        position: point.position,
                        rotation: point.rotation,
                        scale: point.scale,
                    })
                })
                .collect::<io::Result<Vec<_>>>()?;
            let matrices = lycoris_assets::lights::evaluate_tree_with(
                &tree,
                &segments,
                lycoris_assets::transform::translated_root([0.0; 3])?,
                lycoris_assets::transform::ScaleFlagMode::Authored,
                SCENE_NODE_LIMIT,
                |index, _local| (applied_channels[index], None),
            )
            .ok();
            let hierarchy = tree.hierarchy()?;
            let local_object = |index: usize,
                                camera: bool|
             -> Option<lycoris_engine::camera_runtime::SceneObject> {
                if refused_nodes[index] {
                    return None;
                }
                let node = tree.nodes.get(index)?;
                let mut local = lycoris_assets::transform::created_transform(
                    node.node_type(),
                    applied_channels[index],
                );
                if camera {
                    local.rotation =
                        lycoris_assets::camera::loaded_rotation(local.rotation).ok()?;
                }
                let pivot = lycoris_assets::transform::created_transform(
                    node.node_type(),
                    node.pivot_transform().ok()?,
                );
                // Selecting a camera or target detaches the selected object
                // from its authored parent.
                let matrices = lycoris_assets::transform::compose_node(
                    local,
                    pivot,
                    None,
                    node.authored_render_flags().ok()?,
                    lycoris_assets::transform::ScaleFlagMode::Authored,
                )
                .ok()?;
                Some(lycoris_engine::camera_runtime::SceneObject {
                    position: local.position,
                    scale: local.scale,
                    basis: Some(std::array::from_fn(|row| {
                        std::array::from_fn(|column| matrices.base[row][column])
                    })),
                    pivot: [pivot.position[0], pivot.position[1], pivot.position[2], 1.0],
                    // The rotation as tree creation left it (camera remap
                    // applied).
                    posture: Some(local.rotation),
                })
            };
            let position = |index: usize| -> Option<[f32; 3]> {
                let mut ancestor = Some(index);
                for _ in 0..=tree.nodes.len() {
                    let Some(node) = ancestor else { break };
                    if refused_nodes[node] {
                        return None;
                    }
                    ancestor = hierarchy.parents[node];
                }
                let matrix = matrices.as_ref()?.get(index).and_then(Option::as_ref)?;
                Some([matrix.world[0][3], matrix.world[1][3], matrix.world[2][3]])
            };
            entries.try_reserve(bound.len()).map_err(io::Error::other)?;
            for camera in &bound {
                let mut name = [0u8; CAMERA_NAME_BYTES];
                if let Some(source) = tree.nodes.get(camera.node_index).and_then(|node| node.name) {
                    for (slot, byte) in name.iter_mut().zip(source) {
                        *slot = *byte;
                    }
                }
                entries.push(SceneCameraEntry {
                    name,
                    has_target: camera.target_node.is_some(),
                    position: position(camera.node_index),
                    local_object: local_object(camera.node_index, true),
                    target_name: camera
                        .target_node
                        .and_then(|index| tree.nodes.get(index))
                        .and_then(|node| node.name)
                        .map(|source| {
                            let mut name = [0; CAMERA_NAME_BYTES];
                            for (slot, byte) in name.iter_mut().zip(source) {
                                *slot = *byte;
                            }
                            name
                        }),
                    target_position: camera.target_node.and_then(position),
                    target_local_object: camera
                        .target_node
                        .and_then(|index| local_object(index, false)),
                    lens: lycoris_engine::camera_runtime::AuthoredLens {
                        angle_260: camera.record.angle_260,
                        field_274: camera.record.field_274,
                        use_offsets: camera.record.use_offsets,
                        offset_298: camera.record.offset_298,
                        offset_2a8: camera.record.offset_2a8,
                    },
                });
            }
        }
        Ok(entries)
    }

    /// The background SAF's stores on one scene camera or target object at
    /// `frame`: the single-value store's when `include_script_only`, else the
    /// background pass's; once-only entries only right after the apply-once
    /// latch is cleared (`include_once_only`). The controller's own fields
    /// start as `controller`.
    #[allow(clippy::too_many_arguments)]
    fn camera_saf_values(
        &mut self,
        map: u32,
        name: lycoris_engine::world::camera::SceneCameraName,
        frame: f32,
        include_script_only: bool,
        include_once_only: bool,
        controller: lycoris_engine::camera_runtime::SafControllerFields,
        parent_208: Option<lycoris_engine::camera_runtime::ObjectParent>,
    ) -> io::Result<Option<lycoris_engine::camera_runtime::AnimationValues>> {
        let wanted =
            lycoris_assets::camera::requested_camera_name(u32::from(name.selector), name.cut).map(
                |base| {
                    let mut wanted = base.to_vec();
                    if name.target {
                        wanted.extend_from_slice(b"Target");
                    }
                    wanted
                },
            );
        if wanted.is_none() && include_script_only {
            // Cut 0 names the system's own object, which binds no entry, so
            // the single-value store runs none.
            return Ok(self
                .scene_cameras
                .get(&map)
                .and_then(|table| table.animation.as_ref())
                .map(|_| lycoris_engine::camera_runtime::AnimationValues {
                    controller,
                    ..Default::default()
                }));
        }
        self.camera_saf_values_named(
            map,
            wanted.as_deref(),
            name.target,
            frame,
            include_script_only,
            include_once_only,
            controller,
            parent_208,
        )
    }

    /// [`Self::camera_saf_values`] for the node the SAF track `wanted` binds;
    /// `target` is any object other than the active camera. The single-value
    /// store runs only that node's entries; a background pass runs every entry
    /// in list order, so another object's entries still reach the controller's
    /// own fields and the other live objects (types 12/13, 19-21, 79-88,
    /// 332-335), even with no node `wanted`.
    #[allow(clippy::too_many_arguments)]
    fn camera_saf_values_named(
        &mut self,
        map: u32,
        wanted: Option<&[u8]>,
        target: bool,
        frame: f32,
        include_script_only: bool,
        include_once_only: bool,
        controller: lycoris_engine::camera_runtime::SafControllerFields,
        parent_208: Option<lycoris_engine::camera_runtime::ObjectParent>,
    ) -> io::Result<Option<lycoris_engine::camera_runtime::AnimationValues>> {
        use lycoris_assets::animation::{
            Sample, loop_count, max_euler_quaternion, try_sample_channel,
        };
        use lycoris_engine::camera_runtime::{
            ObjectParent, SetValueSample as Stored, SetValueStore, SetValuesMark, r5900,
        };
        let refuse = |message: String| io::Error::new(io::ErrorKind::Unsupported, message);
        let mut values = lycoris_engine::camera_runtime::AnimationValues {
            controller,
            ..Default::default()
        };
        let Some(table) = self.scene_cameras.get(&map).cloned() else {
            return Ok(None); // no prepared FAS answer
        };
        // No background SAF: the camera animation returns.
        let Some(bytes) = table.animation.as_deref() else {
            return Ok(None);
        };
        let Some(animation) = fas::parse(bytes, SEGMENT_LIMIT, Limits::default())? else {
            return Ok(None);
        };
        let mut scratch = Scratch::new();
        scratch.prepare(&animation)?;
        let pass = !include_script_only;
        // The controller's mark and the parent-node type 25/26 entries this
        // pass has stored so far, by object (type 26 compares it).
        let mut mark = SetValuesMark::default();
        let mut parents: Vec<([u8; 16], ObjectParent)> = Vec::new();
        let wanted_key = wanted.map(|name| {
            let mut key = [0u8; 16];
            for (slot, byte) in key.iter_mut().zip(name) {
                *slot = *byte;
            }
            key
        });
        // A selected scene node as the node of its name.
        let scene_parent = |name: lycoris_engine::world::camera::SceneCameraName| {
            let Some(base) =
                lycoris_assets::camera::requested_camera_name(u32::from(name.selector), name.cut)
            else {
                return ObjectParent::Object;
            };
            let mut node = base.to_vec();
            if name.target {
                node.extend_from_slice(b"Target");
            }
            let mut key = [0u8; 16];
            for (slot, byte) in key.iter_mut().zip(&node) {
                *slot = *byte;
            }
            match table.background_nodes.as_ref() {
                Some(nodes) if nodes.contains(&key) => ObjectParent::Node(key),
                _ => ObjectParent::Object,
            }
        };
        // An object's parent before this entry: what the pass stored, else the
        // caller's for the bound object, else the tree parent the standard
        // parameters installed.
        let parent_of = |key: &[u8; 16], parents: &[([u8; 16], ObjectParent)]| {
            if let Some((_, parent)) = parents.iter().rev().find(|(object, _)| object == key) {
                return *parent;
            }
            match parent_208 {
                Some(ObjectParent::Scene(name)) if wanted_key.as_ref() == Some(key) => {
                    scene_parent(name)
                }
                Some(parent) if wanted_key.as_ref() == Some(key) => parent,
                _ => table
                    .background_nodes
                    .as_ref()
                    .and_then(|nodes| nodes.tree_parent(key))
                    .map_or(ObjectParent::None, ObjectParent::Node),
            }
        };
        // A name controller's object: the node of that name, or 0; `None`
        // when the provider keeps no node table.
        let node_key = |node: &[u8]| -> Option<Option<[u8; 16]>> {
            let mut key = [0u8; 16];
            let end = node
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(node.len());
            for (slot, byte) in key.iter_mut().zip(&node[..end]) {
                *slot = *byte;
            }
            let nodes = table.background_nodes.as_ref()?;
            Some(nodes.contains(&key).then_some(key))
        };
        for track in &animation.tracks {
            let name = track.name_bytes();
            let bound = wanted == Some(name);
            if !bound && !pass {
                continue;
            }
            // The background pass skips an entry with +3 bit 0x10, which comes
            // from the track's script-only flag or from map setup halting the
            // node by name; the single-value store applies it.
            if pass && (track.script_only() || halted_by_setting_map(name)) {
                continue;
            }
            let mut key = [0u8; 16];
            for (slot, byte) in key.iter_mut().zip(name) {
                *slot = *byte;
            }
            let has_object = bound
                || table
                    .background_nodes
                    .as_ref()
                    .is_some_and(|nodes| nodes.contains(&key));
            // One entry per channel with a controller; a nonzero +0x0C is +3
            // bit 0x20.
            for channel in track
                .channels
                .iter()
                .filter(|channel| channel.class.is_some() && !channel.keys.is_empty())
                .filter(|channel| include_once_only || channel.per_object_flag == 0)
            {
                // The background pass runs an entry without an object only for
                // the 0xE0..0xEF kinds.
                if !has_object && !(0xe0..0xf0).contains(&channel.slot) {
                    continue;
                }
                // The entry of the marked object (an
                // objectless one while the mark is 0) takes the truncated
                // frame; any other clears the mark.
                let object = has_object.then_some(key);
                let frame = if pass {
                    mark.entry_frame(object, frame)
                } else {
                    frame
                };
                // Types 25/26 of the pass change an object's parent and the
                // mark, which later entries' frames follow.
                if pass && matches!(channel.type_id, 25 | 26) {
                    let Some(object) = object else {
                        return Err(refuse(format!(
                            "camera animation SAF type {} on an objectless entry",
                            channel.type_id
                        )));
                    };
                    let mut name_at = |frame: f32| -> io::Result<Option<Option<[u8; 16]>>> {
                        match try_sample_channel(channel, frame, &mut scratch) {
                            Ok(Sample::Name(node)) => Ok(node_key(node)),
                            Ok(_) => Err(refuse(format!(
                                "camera animation SAF type {} has no name controller",
                                channel.type_id
                            ))),
                            Err(_) => Ok(None),
                        }
                    };
                    let Some(now) = name_at(frame)? else {
                        return Ok(None);
                    };
                    if channel.type_id == 26 {
                        let Some(next) = name_at(r5900::add(1.0, frame))? else {
                            return Ok(None);
                        };
                        mark.store_type_26(object, parent_of(&object, &parents), next);
                    }
                    if let Some(node) = now {
                        parents.push((object, ObjectParent::Node(node)));
                    }
                }
                // Another object's entry matters here only where its case
                // stores outside that object.
                if !bound && !matches!(channel.type_id, 12 | 13 | 19..=21 | 79..=88 | 332..=335) {
                    continue;
                }
                // Store by the entry's type: the first case of each family
                // stores without the loop count, the others keep the largest
                // count. Each case stores the controller's own sample, so
                // posture is the raw quaternion the posture setter keeps, not
                // the load-time camera remap.
                let (store, counted) = lycoris_engine::camera_runtime::set_value_store(
                    channel.type_id,
                    target,
                    channel.parameter_kind,
                )
                .and_then(|stored| {
                    lycoris_engine::camera_runtime::set_value_lane(channel.type_id, channel.axis)
                        .map(|()| stored)
                })
                .map_err(|reason| {
                    refuse(format!(
                        "camera animation SAF type {} on the camera {}: setting the value {reason}",
                        channel.type_id,
                        if !bound {
                            "pass's other object"
                        } else if target {
                            "target"
                        } else {
                            "object"
                        },
                    ))
                })?;
                // Types 28/29 exit before sampling, as the +0x0C tests of
                // 36/68/72/73 do.
                let sample = if matches!(channel.type_id, 28 | 29)
                    || store == SetValueStore::NothingUnsampled
                {
                    Stored::None
                } else {
                    match try_sample_channel(channel, frame, &mut scratch) {
                        Ok(Sample::Scalar(value)) => Stored::Scalar(value),
                        Ok(Sample::Vector(value)) => Stored::Vector(value),
                        Ok(Sample::Quaternion(value)) => Stored::Quaternion(value),
                        // A name controller holds the object found by that name
                        // when the controllers were created, 0 when none.
                        Ok(Sample::Name(node)) if store == SetValueStore::Parent208 => {
                            let Some(node) = node_key(node) else {
                                return Ok(None);
                            };
                            Stored::Node(node)
                        }
                        // Type 26 also asks one frame later.
                        Ok(Sample::Name(node)) if store == SetValueStore::Parent208Marked => {
                            let Some(now) = node_key(node) else {
                                return Ok(None);
                            };
                            let next = match try_sample_channel(
                                channel,
                                r5900::add(1.0, frame),
                                &mut scratch,
                            ) {
                                Ok(Sample::Name(node)) => node_key(node),
                                _ => None,
                            };
                            let Some(next) = next else {
                                return Ok(None);
                            };
                            Stored::NodeFrames { now, next }
                        }
                        Ok(Sample::Name(_) | Sample::LookAt(_)) => {
                            return Err(refuse(format!(
                                "camera animation SAF type {} has a name or look-at controller",
                                channel.type_id
                            )));
                        }
                        Err(_) => return Ok(None),
                    }
                };
                lycoris_engine::camera_runtime::set_value_sample_refusal(channel.type_id, sample)
                    .map_err(|reason| {
                    refuse(format!(
                        "camera animation SAF type {}: setting the value {reason}",
                        channel.type_id
                    ))
                })?;
                if !values.store(store, sample, channel.axis) {
                    return Err(refuse(format!(
                        "camera animation SAF type {} sampled unreadable shape {sample:?}",
                        channel.type_id
                    )));
                }
                // Storing Euler lane 2 converts the whole Euler scratch to a
                // quaternion and sets the entry's object's posture.
                if bound && store == SetValueStore::EulerLane && channel.axis & 0xf == 2 {
                    let euler = values.controller.euler_input().map_err(|reason| {
                        refuse(format!(
                            "camera animation SAF type {}: setting the value {reason}",
                            channel.type_id
                        ))
                    })?;
                    let posture = max_euler_quaternion(euler)?;
                    if !values.store(SetValueStore::Posture, Stored::Quaternion(posture), 0) {
                        return Err(refuse("MaxEuler posture store refused".to_owned()));
                    }
                }
                if bound && counted {
                    values.loop_count = values.loop_count.max(loop_count(channel, frame));
                }
            }
        }
        Ok(Some(values))
    }

    fn load_map_rails(&mut self, map: u32) -> io::Result<Option<MapRailCache>> {
        if let Some(table) = self.scene_cameras.get(&map) {
            return Self::decode_map_rails(&table.scene, table.animation.as_deref());
        }
        let Some(archive) = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            self.source.as_ref(),
            map,
            DEFAULT_READ_LIMIT as usize,
        )?
        else {
            return Ok(None);
        };
        let Some(scene) = archive.decode_attachment(3, DECODE_LIMIT)? else {
            return Ok(None);
        };
        let animation = archive.decode_animation(DECODE_LIMIT)?;
        Self::decode_map_rails(&scene, animation.as_deref())
    }
    fn decode_map_rails(
        scene: &[u8],
        animation_bytes: Option<&[u8]>,
    ) -> io::Result<Option<MapRailCache>> {
        use lycoris_engine::camera_rail::{RailCameraFacts, RailControlPoint, RailTable};
        if scene.is_empty() {
            return Ok(None);
        }
        let segments = chain::segments(&scene, SCENE_NODE_LIMIT)?;
        let owned = match animation_bytes {
            Some(bytes) => match fas::parse(bytes, SEGMENT_LIMIT, Limits::default())? {
                Some(animation) => {
                    fas::OwnedAnimation::try_from_animation(animation, PARSED_CLIP_CACHE_BYTES)?
                }
                None => None,
            },
            None => None,
        };
        let mut cameras: Vec<RailCameraFacts> = Vec::new();
        let mut channels: Vec<RailChannelPair> = Vec::new();
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, SCENE_NODE_LIMIT, SCENE_NODE_LIMIT)?;
            let bound = lycoris_assets::camera::bind(&tree, &segments, SCENE_NODE_LIMIT)?;
            if bound.is_empty() {
                continue;
            }

            let translation = |index: usize| -> io::Result<[f32; 3]> {
                tree.nodes
                    .get(index)
                    .ok_or_else(|| io::Error::other("rail node index outside scene"))?
                    .local_transform()
                    .map(|local| local.position)
            };
            for camera in &bound {
                let Some(name) = tree.nodes.get(camera.node_index).and_then(|node| node.name)
                else {
                    continue;
                };
                let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
                let Some(index) = rail_camera_index(name) else {
                    continue;
                };
                if cameras.len() >= lycoris_engine::camera_rail::RAIL_CAMERA_LIMIT {
                    break;
                }

                let Some(target_node) = camera.target_node else {
                    continue;
                };
                let target_name = tree
                    .nodes
                    .get(target_node)
                    .and_then(|node| node.name)
                    .map(|raw| &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())]);
                let pair = RailChannelPair {
                    camera: owned
                        .as_ref()
                        .and_then(|owned| rail_position_channel(owned.animation(), name)),
                    target: owned
                        .as_ref()
                        .zip(target_name)
                        .and_then(|(owned, target_name)| {
                            rail_position_channel(owned.animation(), target_name)
                        }),
                };
                let points = pair
                    .target
                    .and_then(|(track, channel)| {
                        let animation = owned.as_ref()?.animation();
                        let record = animation.tracks.get(track)?.channels.get(channel)?;
                        let fas::Keys::Vector(keys) = &record.keys else {
                            return None;
                        };
                        Some(
                            keys.iter()
                                .map(|key| RailControlPoint {
                                    position: key.value,
                                    frame: key.time,
                                })
                                .collect::<Vec<_>>(),
                        )
                    })
                    .unwrap_or_default();
                cameras.push(RailCameraFacts {
                    index,
                    points,
                    target_rest: translation(target_node)?,
                    camera_rest: translation(camera.node_index)?,
                    camera_animated: pair.camera.is_some(),
                    target_animated: pair.target.is_some(),
                });
                channels.push(pair);
            }
        }
        if cameras.is_empty() {
            return Ok(None);
        }
        let mut scratch = Scratch::new();
        if let Some(owned) = owned.as_ref() {
            scratch.prepare(owned.animation())?;
        }
        Ok(Some(MapRailCache {
            table: Arc::new(RailTable { cameras }),
            animation: owned.map(Arc::new),
            channels: channels.into(),
            scratch,
        }))
    }

    /// The cache entry for one map, loaded on first use.
    fn map_rails(&mut self, map: u32) -> io::Result<Option<&mut MapRailCache>> {
        if !self.map_rails.contains_key(&map) {
            let loaded = self.load_map_rails(map)?;
            self.map_rails.insert(map, loaded);
        }
        Ok(self.map_rails.get_mut(&map).and_then(Option::as_mut))
    }

    fn load_landscape(&mut self, map: u32) -> io::Result<Option<LandscapeCache>> {
        let Some(archive) = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            self.source.as_ref(),
            map,
            DEFAULT_READ_LIMIT as usize,
        )?
        else {
            return Ok(None);
        };
        Self::decode_landscape(&archive)
    }

    fn decode_landscape(
        archive: &lycoris_assets::map_archive::PreparedMapArchive,
    ) -> io::Result<Option<LandscapeCache>> {
        let Some(bytes) = archive.decode_attachment(5, DECODE_LIMIT)? else {
            return Ok(None);
        };
        let landscape = rlf::parse(&bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        let mut states = Vec::new();
        states
            .try_reserve_exact(landscape.groups.len())
            .map_err(io::Error::other)?;
        let mut exit_contacts = 0u64;
        for group in &landscape.groups {
            states.push(lycoris_assets::landscape::GroupState::from_authored(group)?);
            if group.flags & 7 == 0 {
                for triangle in group.triangles.chunks_exact(12) {
                    let raw = triangle[10];
                    if raw == 0 {
                        continue;
                    }
                    let exit = if raw >= 101 { raw - 100 } else { raw };
                    if exit < 64 {
                        exit_contacts |= 1u64 << exit;
                    }
                }
            }
        }
        let selectable = SelectableGroups::find(&landscape.groups);
        drop(landscape);
        Ok(Some(LandscapeCache {
            geometry_digest: fall_ground::hash_bytes(&bytes),
            bytes: Arc::new(bytes),
            exit_contacts,
            authored: states.clone().into(),
            states,
            field_binding: None,
            field_prepared: false,
            runtime_owner: None,
            selectable,
        }))
    }

    fn load_clip(&mut self, address: ClipAddress) -> io::Result<Option<ClipCache>> {
        let text = format!(
            "{}#{}.{}/{}",
            address.disk.0,
            address.kind(),
            address.entry(),
            address.member()
        );
        let Ok(parsed) = text.parse::<vfs::Address>() else {
            return Ok(None);
        };
        let mut reader = vfs::Vfs::new(self.source.as_ref(), DECODE_LIMIT);
        let Ok(bytes) = Self::read_character_vfs(&self.packing_files, &mut reader, &parsed) else {
            return Ok(None);
        };
        self.decode_clip(bytes)
    }

    fn decode_clip(&mut self, bytes: Vec<u8>) -> io::Result<Option<ClipCache>> {
        let Some(animation) = fas::parse(&bytes, SEGMENT_LIMIT, Limits::default())? else {
            return Ok(None);
        };
        let length = lycoris_assets::animation::play_length(&animation);
        let root = root_proxy(&animation);
        let root_track = root.position.or(root.rotation).map(|(track, _)| track);
        let root_rotation_track = root.rotation.map(|(track, _)| track);
        let root_position_channel = root.position.map(|(_, channel)| channel);
        let root_position_type = root
            .position
            .map(|(track, channel)| animation.tracks[track].channels[channel].type_id);
        let root_rotation_type = root
            .rotation
            .map(|(track, channel)| animation.tracks[track].channels[channel].type_id);
        let names: Vec<Vec<u8>> = animation
            .tracks
            .iter()
            .map(|track| track.name_bytes().to_vec())
            .collect();
        let tracks = animation.tracks.len();
        let pose = Pose::prepare(&animation)?;
        let mut scratch = Scratch::new();
        scratch.prepare(&animation)?;
        let snapshot = lycoris_assets::complement::Snapshot::prepare(tracks)?;
        let binding = lycoris_assets::complement::Binding::identity(tracks)?;
        let report = lycoris_assets::complement::ComplementReport::prepare(&animation)?;
        let allowance = self
            .parsed_clip_budget
            .saturating_sub(self.parsed_clip_bytes);
        let parsed = match fas::OwnedAnimation::try_from_animation(animation, allowance) {
            Ok(Some(parsed)) => {
                self.parsed_clip_bytes += parsed.retained_bytes();
                self.parsed_clip_count += 1;
                Some(parsed)
            }
            Ok(None) => {
                self.parsed_clip_fallbacks += 1;
                None
            }
            Err(_) => {
                // Parsing above already established validity. Optional owned
                // storage failure must not turn that valid clip unavailable.
                self.parsed_clip_fallbacks += 1;
                self.parsed_clip_allocation_refusals += 1;
                None
            }
        };
        Ok(Some(ClipCache {
            bytes,
            parsed,
            pose,
            scratch,
            snapshot,
            binding,
            report,
            tracks,
            duration: length.duration,
            last_key_frame: length.last_key_frame,
            root_track,
            root_rotation_track,
            root_position_channel,
            root_position_type,
            root_rotation_type,
            names,
        }))
    }

    /// The map's own nested `Kods`, which is attachment slot 2 of the map
    /// archive on disc (`disk = map + 206`).
    fn map_table(&mut self, map: u32) -> io::Result<Option<Arc<Vec<u8>>>> {
        if let Some(entry) = self.map_scripts.get(&map) {
            return Ok(entry.clone());
        }
        let decoded = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            self.source.as_ref(),
            map,
            DEFAULT_READ_LIMIT as usize,
        )?
        .and_then(|archive| archive.decode_attachment(2, DECODE_LIMIT).ok().flatten())
        .map(Arc::new);
        self.map_scripts.insert(map, decoded.clone());
        Ok(decoded)
    }

    /// One event-file script payload, split-borrowed so the owned source and
    /// the table cache can be used together.
    pub fn payload(&mut self, high: bool, file: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        let Self { source, files, .. } = self;
        files.script_payload(source.as_ref(), high, file, script)
    }

    fn admit_event(&mut self, file: i32, script: u32, payload: Arc<[u8]>) -> io::Result<()> {
        use lycoris_engine::session::{
            DiscoveryLimits, EventEntry, LAYOUT_VERSION, PreparedEvent, PreparedIdentity,
        };
        if self.admitted_events.contains(&(file, script)) {
            return Ok(());
        }
        let identity = PreparedIdentity {
            source_revision: self.source_revision.clone().unwrap_or_default(),
            build: self.build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        };

        let prepared = PreparedEvent::discover_with_files(
            identity,
            EventEntry {
                file,
                script,
                mode: 1,
                schedule_percent: 0.0,
            },
            payload,
            DiscoveryLimits {
                scripts: 1,
                ..DiscoveryLimits::default()
            },
            |_| Ok(None),
        )?;
        let visual_maps = prepared
            .dependencies
            .maps
            .iter()
            .map(|entry| entry.value)
            .collect::<Vec<_>>();

        // An event loaded during play is started by a script Run, so whatever
        // this prepares is a synchronous stall of that Run. Its characters are
        // loaded by the script straight away (Command 0x20 in the same Run), so
        // they are prepared here. Its maps are only the targets of map changes
        // it may make: the Journey pig's script names all fourteen warp
        // destinations, a long stall on its first open. A map is read from disc
        // when the game changes to it, behind the change's fade, and every map
        // lookup here loads on demand, so maps are left to the change itself.
        // The pre-session prewarm (`prewarm`) still prepares an event's maps.
        let characters = lycoris_engine::session::Dependencies {
            characters: prepared.dependencies.characters.clone(),
            ..Default::default()
        };
        self.prewarm_with_map_reader(
            &characters,
            || false,
            lycoris_assets::map_archive::PreparedMapArchive::load_in_session,
        )?;
        for map in visual_maps {
            if !self.pending_visual_maps.contains(&map) {
                self.pending_visual_maps.push(map);
            }
        }
        self.admitted_events.insert((file, script));
        Ok(())
    }

    /// The event files that hold at least one script, with their script list.
    /// This is the Cutscenes browser's index, and it is the same walk
    /// `event-sweep` performs — the browser can never list an event the sweep
    /// could not reach.
    pub fn event_index(&mut self, high: bool, limit: usize) -> io::Result<Vec<(u32, Vec<usize>)>> {
        let count = self.files.file_count(high)?.min(limit);
        let mut rows = Vec::new();
        for file in 0..count as u32 {
            let Self { source, files, .. } = self;
            let scripts = files.scripts(source.as_ref(), high, file)?;
            if scripts.is_empty() {
                continue;
            }
            rows.try_reserve(1).map_err(io::Error::other)?;
            rows.push((file, scripts));
        }
        Ok(rows)
    }

    /// The identified build the provider classifies packages against.
    #[must_use]
    pub fn build(&self) -> GameBuild {
        self.build
    }

    pub fn basic_font(&mut self) -> lycoris_engine::message::FontMetrics {
        use lycoris_engine::message::FontMetrics;
        if let Some(answer) = &self.font {
            return answer.clone();
        }
        let answer = match read_basic_font(self.source.as_ref(), self.build) {
            Ok(font) => FontMetrics::Attached(Arc::new(font)),
            Err(error) => FontMetrics::Unavailable(format!(
                "disc file {} font data unreadable on {:?} source: {error}",
                lycoris_formats::font::FONT_FILE.0,
                self.build
            )),
        };
        self.font = Some(answer.clone());
        answer
    }

    pub fn refuse_basic_font(&mut self, reason: &str) -> io::Result<()> {
        if self.font.is_some() {
            return Err(invalid(
                "the basic font is already attached; the NULL arm is a starting condition, not a \
                 mid-session change"
                    .to_owned(),
            ));
        }
        self.font = Some(lycoris_engine::message::FontMetrics::Unavailable(
            reason.to_owned(),
        ));
        Ok(())
    }

    #[must_use]
    fn font_report(&self) -> (bool, u64) {
        let Some(font) = self
            .font
            .as_ref()
            .and_then(lycoris_engine::message::FontMetrics::font)
        else {
            return (false, 0);
        };
        let arrays = lycoris_formats::font::SPACING_MEMBERS
            .iter()
            .filter(|((page, half), _)| font.spacing(*page, *half).is_some())
            .count() as u64;
        (true, arrays)
    }

    /// Every counter this provider keeps, for a report that states what the
    /// session's dependency resolution actually reached.
    ///
    /// These are **reporting only**: nothing here reaches a published tick, and
    /// the same counters are produced whichever binary owns the provider.
    #[must_use]
    pub fn counts(&self) -> AssetCounts {
        AssetCounts {
            event_script_hits: self.event_script_hits,
            event_script_misses: self.event_script_misses,
            map_script_hits: self.map_script_hits,
            map_script_misses: self.map_script_misses,
            person_misses: self.person_misses,
            package_hits: self.package_hits,
            package_misses: self.package_misses,
            look_hits: self.look_hits,
            look_misses: self.look_misses,
            packet_hits: self.packet_hits,
            packet_misses: self.packet_misses,
            clip_hits: self.clip_hits,
            clip_misses: self.clip_misses,
            ground_hits: self.ground_hits,
            ground_misses: self.ground_misses,
            cross_hits: self.cross_hits,
            cross_misses: self.cross_misses,
            landscape_maps: self.landscape_maps,
            landscape_absent: self.landscape_absent,
            landscape_groups: self.landscape_groups,
            rig_hits: self.rig_hits,
            rig_misses: self.rig_misses,
            rig_managers: self.rig_managers,
            pack_hits: self.pack_hits,
            pack_misses: self.pack_misses,
            pack_emitters: self.pack_emitters,
            pack_refused: self.pack_refused,
            poses_sampled: self.poses_sampled,
            poses_blended: self.poses_blended,
            ez_hits: self.ez_hits,
            ez_misses: self.ez_misses,
            voice_hits: self.voices.hits(),
            voice_misses: self.voices.misses(),
            clips_cached: self.clips.len() as u64,
            field_motion_entries: self.field_motion.len() as u64,
            field_motion_fixed_bytes: self.field_motion.bytes() as u64,
            parsed_clip_bytes: self.parsed_clip_bytes as u64,
            parsed_clips_cached: self.parsed_clip_count,
            parsed_clip_fallbacks: self.parsed_clip_fallbacks,
            parsed_clip_allocation_refusals: self.parsed_clip_allocation_refusals,
            packages_cached: self.packages.len() as u64,
            landscapes_cached: self.landscapes.len() as u64,
            map_particles_cached: self.map_particles.len() as u64,
            map_winds_cached: self.map_winds.len() as u64,
            map_wind_bytes: self
                .map_winds
                .values()
                .flatten()
                .map(|pack| pack.retained_bytes() as u64)
                .sum::<u64>()
                + self
                    .map_wind_sampler
                    .as_ref()
                    .map_or(0, |sampler| sampler.retained_bytes() as u64),
            map_particle_active_bytes: self
                .map_particles
                .values()
                .flatten()
                .filter(|pack| Arc::strong_count(pack) > 1)
                .map(|pack| pack.retained_bytes() as u64)
                .sum::<u64>()
                + self
                    .map_particle_sampler
                    .as_ref()
                    .map_or(0, |sampler| sampler.retained_bytes() as u64),
            map_particle_evictable_bytes: self
                .map_particles
                .values()
                .flatten()
                .filter(|pack| Arc::strong_count(pack) == 1)
                .map(|pack| pack.retained_bytes() as u64)
                .sum(),
            actor_particles_cached: self.actor_particles.len() as u64,
            actor_particles_with_tree: self.actor_particles.values().flatten().count() as u64,
            actor_particle_active_bytes: self
                .actor_particles
                .values()
                .flatten()
                .filter(|pack| Arc::strong_count(pack) > 1)
                .map(|pack| pack.retained_bytes() as u64)
                .sum(),
            models_cached: self.models.len() as u64,
            rmf_cached: self.rmf.len() as u64,
            font_attached: self.font_report().0,
            font_spacing_arrays: self.font_report().1,
            combat_tables_bytes: self.combat_source.tables_bytes() as u64,
            combat_algorithms_bytes: self.combat_source.algorithms_bytes() as u64,
            combat_algorithms_cached: self.combat_source.algorithm_count() as u64,
            combat_characters_prepared: self.combat_source.character_count() as u64,
        }
    }
}

fn read_basic_font(
    source: &dyn AssetSource,
    build: GameBuild,
) -> io::Result<lycoris_formats::font::Font> {
    use lycoris_formats::font::{FONT_FILE, Font, Limits};
    let limits = Limits::default();
    let size = source.size(FONT_FILE)?;
    if size > limits.max_file_bytes as u64 {
        return Err(invalid(format!(
            "disc file {} is {size} bytes, above the {} byte cap",
            FONT_FILE.0, limits.max_file_bytes
        )));
    }
    let bytes = source.read_range(FONT_FILE, 0, size)?;
    Font::parse(&bytes, build, &limits)
}

/// The reporting hooks of [`SourceAssets`], read off the shared provider so
/// both binaries can print the same rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AssetCounts {
    pub event_script_hits: u64,
    pub event_script_misses: u64,
    pub map_script_hits: u64,
    pub map_script_misses: u64,
    pub person_misses: u64,
    pub package_hits: u64,
    pub package_misses: u64,
    pub look_hits: u64,
    pub look_misses: u64,
    pub packet_hits: u64,
    pub packet_misses: u64,
    pub clip_hits: u64,
    pub clip_misses: u64,
    pub ground_hits: u64,
    pub ground_misses: u64,
    pub cross_hits: u64,
    pub cross_misses: u64,
    pub landscape_maps: u64,
    pub landscape_absent: u64,
    pub landscape_groups: u64,
    pub rig_hits: u64,
    pub rig_misses: u64,
    pub rig_managers: u64,
    pub pack_hits: u64,
    pub pack_misses: u64,
    pub pack_emitters: u64,
    pub pack_refused: u64,
    pub poses_sampled: u64,
    pub poses_blended: u64,
    pub ez_hits: u64,
    pub ez_misses: u64,
    pub voice_hits: u64,
    pub voice_misses: u64,
    /// Cache occupancy: how many distinct answers were kept.
    pub clips_cached: u64,
    pub field_motion_entries: u64,
    /// Fixed inline provider storage, excluding allocator metadata and RSS.
    pub field_motion_fixed_bytes: u64,
    /// Additional owned parse storage, including actual collection capacities.
    pub parsed_clip_bytes: u64,
    pub parsed_clips_cached: u64,
    /// Valid clips kept on the original parse path after budget/allocation refusal.
    pub parsed_clip_fallbacks: u64,
    pub parsed_clip_allocation_refusals: u64,
    pub packages_cached: u64,
    pub landscapes_cached: u64,
    pub map_particles_cached: u64,
    pub map_winds_cached: u64,
    pub map_wind_bytes: u64,
    /// Cached source allocations also pinned by a live world or snapshot.
    pub map_particle_active_bytes: u64,
    /// Source allocations held only by this cache, so they can be evicted.
    pub map_particle_evictable_bytes: u64,
    /// `(disk, selector)` pairs asked for their own effect tree, how many
    /// declared one, and the bytes a live session still shares.
    pub actor_particles_cached: u64,
    pub actor_particles_with_tree: u64,
    pub actor_particle_active_bytes: u64,
    pub models_cached: u64,
    pub rmf_cached: u64,

    pub font_attached: bool,
    pub font_spacing_arrays: u64,
    /// Preparation-owned combat storage; includes shared Arcs once per allocation.
    pub combat_tables_bytes: u64,
    pub combat_algorithms_bytes: u64,
    pub combat_algorithms_cached: u64,
    /// Includes archives whose algorithm list was authored absent.
    pub combat_characters_prepared: u64,
}

/// Pull one `EVD` member out of a `Kods` container.
fn kods_member(bytes: &[u8], member: u32) -> io::Result<Option<Arc<[u8]>>> {
    let kods = Kods::parse(bytes, 0)?;
    let Some(entry) = kods
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot as u32 == member)
    else {
        return Ok(None);
    };
    let Some(payload) = bytes.get(entry.offset..entry.offset.saturating_add(entry.bytes)) else {
        return Ok(None);
    };
    if payload.get(..4) != Some(b"EVD\x01") {
        return Ok(None);
    }
    Ok(Some(Arc::from(payload)))
}

/// Borrow one exact internal Kods member, bounded by the following slot rather
/// than by the enclosing allocation tail. This matters for action data's two
/// Kods levels: a bare engine pointer to outer member 2 still has the rest of
/// the action record behind it, but parsing the nested table must not let its
/// last EVD member absorb those unrelated bytes.
fn kods_member_slice(bytes: &[u8], member: u32) -> io::Result<Option<&[u8]>> {
    let kods = Kods::parse(bytes, 0)?;
    let Some(entry) = kods
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot as u32 == member)
    else {
        return Ok(None);
    };
    Ok(bytes.get(entry.offset..entry.offset.saturating_add(entry.bytes)))
}

impl SourceAssets {
    /// One step of [`EventAssets::read_disc`], parents first.
    fn read_disc_key(
        &mut self,
        key: &lycoris_core::snapshot::disc::DiscKey,
    ) -> io::Result<Arc<[u8]>> {
        use lycoris_core::snapshot::disc::{self, DiscKey};
        if let Some(bytes) = self.disc_reads.get(key).and_then(std::sync::Weak::upgrade) {
            return Ok(bytes);
        }
        let short = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "a saved disc slice is past its source",
            )
        };
        let bytes: Arc<[u8]> = match key {
            DiscKey::Range {
                disk,
                offset,
                length,
            } => {
                let bytes = self.source.read_range(DiskIndex(*disk), *offset, *length)?;
                if bytes.len() as u64 != *length {
                    return Err(short());
                }
                bytes.into()
            }
            DiscKey::Slice {
                parent,
                start,
                length,
            } => {
                let parent = self.read_disc_key(parent)?;
                let start = usize::try_from(*start).map_err(|_| short())?;
                let end = start
                    .checked_add(usize::try_from(*length).map_err(|_| short())?)
                    .ok_or_else(short)?;
                Arc::from(parent.get(start..end).ok_or_else(short)?)
            }
            DiscKey::Slz { parent } => {
                let parent = self.read_disc_key(parent)?;
                Arc::from(lycoris_engine::character_files::decode_first_slz(&parent)?)
            }
            DiscKey::Decoded { parent, offset } => {
                let parent = self.read_disc_key(parent)?;
                let block = parent
                    .get(usize::try_from(*offset).map_err(|_| short())?..)
                    .ok_or_else(short)?;
                lycoris_engine::model_resources::decoded(block)?.ok_or_else(short)?
            }
            DiscKey::SplitDecoded { parent, offset } => {
                let parent = self.read_disc_key(parent)?;
                let block = parent
                    .get(usize::try_from(*offset).map_err(|_| short())?..)
                    .ok_or_else(short)?;
                let mut decoder = lycoris_engine::model_development::split::SplitDecoder::new(
                    block,
                    lycoris_engine::model_resources::LIMIT,
                )?;
                // The largest budget `step` takes: the game's budget is an i32.
                while !decoder.step(i32::MAX as u32)? {}
                Arc::from(decoder.output())
            }
            DiscKey::MapAttachment { map, attachment } => {
                let archive = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
                    self.source.as_ref(),
                    *map,
                    DEFAULT_READ_LIMIT as usize,
                )?
                .ok_or_else(short)?;
                archive
                    .decode_attachment(usize::from(*attachment), 32 * 1024 * 1024)?
                    .ok_or_else(short)?
                    .into()
            }
            DiscKey::Character { address } => {
                let parsed = address.parse::<vfs::Address>().map_err(io::Error::other)?;
                Arc::from(self.read_character_disc(&parsed)?)
            }
            DiscKey::TaskArtifact { number } => {
                task_artifact::prepare(self.source.as_ref(), *number)?
                    .ok_or_else(short)?
                    .decoded
            }
            DiscKey::Vfs { address, member } => {
                let parsed = address.parse::<vfs::Address>().map_err(io::Error::other)?;
                let member = match member {
                    Some(member) => Some(self.read_disc_key(member)?),
                    None => None,
                };
                let mut reader = vfs::Vfs::new(self.source.as_ref(), DECODE_LIMIT);
                match member {
                    Some(member) => reader.read_prepared(&parsed, member.to_vec())?,
                    None => reader.read(&parsed)?,
                }
                .into()
            }
        };
        disc::note(&bytes, key.clone());
        self.disc_reads.retain(|_, held| held.strong_count() > 0);
        self.disc_reads.insert(key.clone(), Arc::downgrade(&bytes));
        Ok(bytes)
    }
}

impl EventAssets for SourceAssets {
    fn read_disc(
        &mut self,
        key: &lycoris_core::snapshot::disc::DiscKey,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.read_disc_key(key).map(Some)
    }
    fn prepare_battle_face_icons(&mut self) -> io::Result<Option<[u8; 32]>> {
        if let Some(digest) = self.battle_face_icons_digest {
            return Ok(Some(digest));
        }
        let revision = self.source.revision()?;
        let icons = item_window::FaceIcons::load(self.source.as_ref())?;
        let digest = icons.content_digest();
        self.source.validate_revision(&revision)?;
        self.battle_face_icons_digest = Some(digest);
        Ok(Some(digest))
    }

    fn prepare_sound_bank(
        &mut self,
        kind: u8,
        alias: u32,
    ) -> io::Result<Option<lycoris_engine::world::SoundBankAdmission>> {
        self.sound_banks.prepare(self.source.as_ref(), kind, alias)
    }
    fn prepare_native_sound_bank(
        &mut self,
        slot: i32,
        kind: u8,
        alias: u32,
    ) -> io::Result<Option<lycoris_engine::native_sound::NativeSoundBankAdmission>> {
        // The other voice source answers only for the speakers a plan gives
        // it; an event bank's crowd vocals (kind 5) go with the rest.
        let other = |plan: &lycoris_formats::voice_cast::VoicePlan| {
            if kind == 5 {
                plan.rest_uses_other()
            } else {
                plan.uses_other(u32::from(kind), alias)
            }
        };
        let lanes = self
            .recording_plans
            .each_ref()
            .map(|plan| plan.as_ref().map(other));
        self.native_sound_banks.prepare(
            self.source.as_ref(),
            slot,
            kind,
            alias,
            self.voices_primary
                .as_ref()
                .filter(|_| other(&self.voice_plan))
                .map(voice_source::SecondaryVoiceSource::path),
            self.voices_secondary
                .as_ref()
                .map(voice_source::SecondaryVoiceSource::path),
            lanes,
        )
    }
    fn prepare_battle_tables(
        &mut self,
    ) -> io::Result<Option<Arc<lycoris_engine::combat::assets::BattleSourceTables>>> {
        self.prepare_combat_tables().map(Some)
    }

    fn prepare_battle_character_models(&mut self, models: &[(u16, u8)]) -> io::Result<()> {
        SourceAssets::prepare_battle_character_models(self, models)
    }

    fn prepare_battle_algorithms(
        &mut self,
        characters: &[u16],
    ) -> io::Result<Option<BTreeMap<(u16, u16), Arc<lycoris_formats::bcb::BcbFile>>>> {
        self.prepare_combat_algorithms(characters).map(Some)
    }

    fn prepared_map_vibration(
        &mut self,
        map: u32,
    ) -> io::Result<Option<lycoris_engine::world::vibration::PreparedVibMember>> {
        Ok(self.map_vibration.get(&map).cloned())
    }
    fn schedule_reads_idle(&self) -> Option<bool> {
        // Schedule tables are installed synchronously when requested.
        Some(true)
    }
    fn prepare_global_vibration(
        &mut self,
        sector: u32,
        bytes: u32,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let offset = u64::from(sector) * 2048;
        let length = u64::from(bytes);
        if length == 0 || length > DECODE_LIMIT as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid vibration range",
            ));
        }
        let data = self.source.read_range(DiskIndex(181), offset, length)?;
        Ok(Some(data.into()))
    }

    fn global_vibration_lookup(
        &mut self,
        number: u16,
    ) -> io::Result<Option<lycoris_engine::world::vibration::GlobalVibLookup>> {
        use lycoris_engine::world::vibration::{GlobalVibLookup, global_vibration_offset};
        // The vibration data is the relocated data index's member 8; relocation
        // leaves its 0xFFFFFFFF sentinel in place.
        let root = Kods::parse(&self.files.index, 0)?;
        if root.raw(8, false)? == u32::MAX {
            return Ok(Some(GlobalVibLookup::Sentinel));
        }
        let base = root
            .internal_address(8)?
            .ok_or_else(|| invalid("datacenter index member 8 is unaddressable".to_owned()))?;
        global_vibration_offset(&self.files.index, base, number).map(Some)
    }
    fn prepared_map_sound_bank(
        &mut self,
        map: u32,
    ) -> io::Result<Option<lycoris_engine::world::audio::MapSoundBank>> {
        Ok(self.map_sound.get(&map).copied())
    }
    fn retained_event_archive(&self, file: i32, script: u32) -> Option<Arc<[u8]>> {
        if file < 0 {
            return None;
        }
        self.files
            .retained_archives
            .get(&(file & 0x8000 != 0, (file & 0x7fff) as u32, script))
            .cloned()
    }
    fn bgm_service_port(
        &mut self,
    ) -> io::Result<Option<Arc<dyn lycoris_engine::bgm_service::BgmServicePort>>> {
        let lanes = self.recording_lanes();
        self.bgm_factory
            .as_mut()
            .map(|factory| factory.service_with_sound(self.source.as_ref(), lanes))
            .transpose()
            .map(Option::flatten)
    }
    fn prepare_bgm_source(
        &mut self,
        music: u32,
    ) -> io::Result<Option<lycoris_engine::bgm_source::BgmPreparedAdmission>> {
        let Self {
            bgm_factory,
            source,
            source_revision,
            ..
        } = self;
        match bgm_factory {
            Some(factory) => factory.prepare(source.as_ref(), music, source_revision.as_deref()),
            None => Ok(None),
        }
    }
    #[cfg(feature = "step2-debug")]
    fn debug_map_exists(&mut self, map: u16) -> io::Result<bool> {
        Ok(self
            .source
            .size(DiskIndex(catalog::MAP_BASE + u32::from(map)))
            .is_ok_and(|bytes| bytes != 0))
    }
    #[cfg(feature = "step2-debug")]
    fn debug_editor_source(
        &mut self,
    ) -> io::Result<Option<lycoris_engine::debug_editors::DebugEditorSource>> {
        self.load_debug_editor_source().map(Some)
    }
    fn camp_technique_costs(
        &mut self,
        character: u16,
        style: u8,
        weapon_class: u8,
    ) -> io::Result<Option<[u8; 12]>> {
        let archive = match self.technique_archive.take() {
            Some(archive) => archive,
            None => lycoris_formats::camp_technique::TechniqueArchive::load(self.source.as_ref())?,
        };
        let costs = archive
            .select(character, style, weapon_class)
            .map(|data| data.costs);
        self.technique_archive = Some(archive);
        costs.map(Some)
    }

    fn prepared_camp_technique_names(
        &mut self,
        character: u16,
        style: u8,
        weapon_class: u8,
    ) -> io::Result<Option<Arc<[u8]>>> {
        combat_source::cached_technique_names(
            self.technique_archive.as_ref(),
            character,
            style,
            weapon_class,
        )
    }

    fn equipment_skill_effects(&mut self) -> io::Result<Option<Vec<[u32; 6]>>> {
        self.other_data_member(5, 2)?
            .map(|bytes| {
                if bytes.len() % 24 != 0 {
                    return Err(invalid("skill effect table has a partial record".into()));
                }
                Ok(bytes
                    .chunks_exact(24)
                    .map(|row| {
                        std::array::from_fn(|i| {
                            u32::from_le_bytes(row[i * 4..i * 4 + 4].try_into().unwrap())
                        })
                    })
                    .collect())
            })
            .transpose()
    }

    fn camp_hero_skill_requirements(&mut self) -> io::Result<Option<[[u16; 11]; 4]>> {
        item_window::read_hero_skill_requirements(self.source.as_ref()).map(Some)
    }

    fn camp_technique_selector(
        &mut self,
        character: u16,
        style: u8,
        weapon_class: u8,
    ) -> io::Result<Option<u8>> {
        let archive = match self.technique_archive.take() {
            Some(archive) => archive,
            None => lycoris_formats::camp_technique::TechniqueArchive::load(self.source.as_ref())?,
        };
        let selector = archive
            .select(character, style, weapon_class)
            .map(|data| data.weapon_selector);
        self.technique_archive = Some(archive);
        selector.map(Some)
    }

    fn model_reads_idle(&self) -> Option<bool> {
        // The source provider performs model reads synchronously. Pending
        // per-character requests stay in World until each one completes.
        Some(true)
    }

    fn model_selection_exists(
        &mut self,
        disk: DiskIndex,
        selector: u8,
    ) -> io::Result<Option<bool>> {
        let key: ModelKey = (disk.0, Some(selector));
        if !self.model_slots.contains_key(&key) {
            let _ = self.package_facts_for(disk, Some(selector))?;
        }
        Ok(Some(
            self.model_slots.get(&key).copied().flatten().is_some(),
        ))
    }

    fn model_read_complete(&mut self, disk: DiskIndex, selector: u8) -> io::Result<Option<bool>> {
        // The model chain, not PackageFacts/RCAD, is the selected modeling
        // data. Preserve an actual source I/O failure instead of turning it
        // into a completed read or an absent authored model.
        let key: ModelKey = (disk.0, Some(selector));
        if self
            .models
            .get(&key)
            .is_some_and(|bytes| bytes.as_ref().is_some_and(|bytes| !bytes.is_empty()))
        {
            return Ok(Some(true));
        }
        if !self.model_slots.contains_key(&key) {
            let _ = self.package_facts_for(disk, Some(selector))?;
        }
        let Some(slot) = self.model_slots.get(&key).copied().flatten() else {
            return Ok(None);
        };
        let address: vfs::Address = format!("{}#0.{slot}/1~0", disk.0)
            .parse()
            .map_err(io::Error::other)?;
        let mut reader = match self.datacenter.take() {
            Some(center) => vfs::Vfs::with_center(self.source.as_ref(), DECODE_LIMIT, center),
            None => vfs::Vfs::new(self.source.as_ref(), DECODE_LIMIT),
        };
        let read = Self::read_character_vfs(&self.packing_files, &mut reader, &address);
        self.datacenter = reader.into_center();
        let bytes = read?;
        if bytes.is_empty() {
            return Ok(None);
        }
        self.models.insert(key, Some(bytes));
        Ok(Some(true))
    }

    fn storage_queue_idle(&self) -> Option<bool> {
        // AssetSource::read_range and every gameplay preparation here return
        // synchronously. No async gameplay I/O remains after a returned call.
        // Picture/audio output workers have independent host caches; pending
        // engine requests are aggregated by World before this can clear a wait.
        Some(true)
    }

    fn warp_region(
        &mut self,
        region: u8,
    ) -> io::Result<Option<lycoris_engine::message::warp::WarpRegion>> {
        if self.warp_source.is_none() {
            self.warp_source = Some(warp_data::WarpSource::load(self.source.as_ref())?);
        }
        let Some(source) = self.warp_source.as_ref().and_then(Option::as_ref) else {
            return Ok(None);
        };
        let Some(member) = source.regions.get(usize::from(region)) else {
            return Ok(None);
        };
        lycoris_engine::message::warp::WarpRegion::parse(&member.points, member.names.clone())
            .map(Some)
    }

    fn proper_name_words(&mut self, kind: u8, id: u16) -> io::Result<Option<Vec<u16>>> {
        Ok(self.proper_names.words(kind, id))
    }

    /// The Camp message files, read with the same loaders the app's Camp
    /// drawing uses (`item_window::read_message_data` /
    /// `ItemDescriptions::load_member`), so both sides see the same packets.
    /// A file that cannot be read is not loaded (`Ok(None)`): the Camp's
    /// message start then answers -1 and the game carries on.
    fn camp_message_packets(
        &mut self,
        source: lycoris_engine::message::text_pool::CampTextSource,
    ) -> io::Result<Option<Arc<lycoris_engine::message::text_pool::CampPackets>>> {
        use lycoris_engine::message::text_pool::{CampPackets, CampTextSource};
        let file = match source {
            // The event's own RMF: the engine holds it, nothing to load here.
            CampTextSource::TrainingEvent => return Ok(None),
            CampTextSource::MessageData(number) => {
                item_window::read_message_data(self.source.as_ref(), number)
                    .and_then(|bytes| item_window::ItemDescriptions::from_rmf(&bytes, self.build))
            }
            CampTextSource::OtherData { container, member } => {
                item_window::ItemDescriptions::load_member(
                    self.source.as_ref(),
                    self.build,
                    usize::from(container),
                    usize::from(member),
                )
            }
            CampTextSource::MapPointNames(region) => {
                if self.warp_source.is_none() {
                    match warp_data::WarpSource::load(self.source.as_ref()) {
                        Ok(source) => self.warp_source = Some(source),
                        Err(_) => return Ok(None),
                    }
                }
                let Some(member) = self
                    .warp_source
                    .as_ref()
                    .and_then(Option::as_ref)
                    .and_then(|source| source.regions.get(usize::from(region)))
                else {
                    return Ok(None);
                };
                item_window::ItemDescriptions::from_rmf(&member.names, self.build)
            }
            CampTextSource::MapNames(map) => {
                // The same map archive attachment the app's map-name loader
                // reads (`item_window_draw::load_map_name_packet`).
                let archive = match lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
                    self.source.as_ref(),
                    map,
                    DEFAULT_READ_LIMIT as usize,
                ) {
                    Ok(Some(archive)) => archive,
                    _ => return Ok(None),
                };
                match archive.decode_attachment(6, DEFAULT_READ_LIMIT as usize) {
                    Ok(Some(container)) => {
                        item_window::ItemDescriptions::from_rmf(&container, self.build)
                    }
                    _ => return Ok(None),
                }
            }
            CampTextSource::Technique {
                character,
                style,
                weapon,
            } => {
                let archive = match self.technique_archive.take() {
                    Some(archive) => archive,
                    None => match lycoris_formats::camp_technique::TechniqueArchive::load(
                        self.source.as_ref(),
                    ) {
                        Ok(archive) => archive,
                        Err(_) => return Ok(None),
                    },
                };
                let selected = archive.select_slot(character, style, weapon);
                self.technique_archive = Some(archive);
                match selected {
                    Ok(Some(data)) => {
                        item_window::ItemDescriptions::from_rmf(&data.rmf, self.build)
                    }
                    _ => return Ok(None),
                }
            }
        };
        let Ok(file) = file else {
            return Ok(None);
        };
        Ok(Some(Arc::new(CampPackets {
            packets: (0..file.packet_count())
                .map(|packet| {
                    u16::try_from(packet)
                        .ok()
                        .and_then(|packet| file.packet(packet))
                        .map(Arc::<[u8]>::from)
                })
                .collect(),
        })))
    }

    fn camp_item_name_words(&mut self, item: u16) -> io::Result<Option<Vec<u16>>> {
        Ok(self.proper_names.words(2, item))
    }

    fn prepare_process_task(
        &mut self,
        number: u8,
    ) -> io::Result<Option<lycoris_engine::world::application::TaskArtifact>> {
        task_artifact::prepare(self.source.as_ref(), number)
    }

    fn persistence_main_loop_identity(&self) -> Option<[u8; 32]> {
        self.persistence_identity
    }
    fn host_aa_main_loop_identity(&self) -> Option<[u8; 32]> {
        self.host_aa_identity
    }

    fn packing_file_size(&mut self, file: u16) -> io::Result<Option<u64>> {
        if file == 0 {
            return Ok(Some(0));
        }
        let disk = DiskIndex(2425 + u32::from(file));
        match self.source.size(disk) {
            Ok(length) => Ok(Some(length)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Some(0)),
            Err(error) => Err(error),
        }
    }

    fn prepare_packing_file(&mut self, file: u16) -> io::Result<Option<Arc<[u8]>>> {
        SourceAssets::prepare_packing_file(self, file)
    }

    fn set_packing_files(&mut self, files: &lycoris_engine::world::packing_files::PackingFiles) {
        self.sync_packing_files(files);
    }
    fn item_parameter_table(&mut self) -> io::Result<Option<Arc<[u8]>>> {
        if let Some(cached) = &self.item_parameters {
            return Ok(cached.clone());
        }

        let decoded = session_initializer::decode_parameter_file(
            self.source.as_ref(),
            DiskIndex(23),
            2 * 1024 * 1024,
        );
        let bytes = match decoded {
            Ok(bytes) => {
                lycoris_formats::item_parameters::ItemParameters::parse(&bytes, 1024)?;
                Some(Arc::<[u8]>::from(bytes))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        self.item_parameters = Some(bytes.clone());
        Ok(bytes)
    }

    fn script_texture(
        &mut self,
        index: u8,
        id: i16,
    ) -> io::Result<Option<Arc<lycoris_formats::paf::TexturePageImage>>> {
        if id < 0 {
            return Ok(None);
        } // The debug host-file path is absent from AssetSource.
        let page = if id == 0 && index == 0 {
            lycoris_formats::paf::read_system_page(self.build, 32 * 1024 * 1024)?
        } else if id == 0 && index == 1 {
            // The resident talk/window page is the complete disc190 FIS,
            // not member zero of an indexed texture pack. This is the same
            // source used by the app's WindowFramePage and name plate.
            let bytes = session_initializer::decode_parameter_file(
                self.source.as_ref(),
                DiskIndex(190),
                32 * 1024 * 1024,
            )?;
            lycoris_formats::paf::TexturePageImage::new(bytes, 0, 32 * 1024 * 1024)?
        } else {
            crate::item_window::read_texture_page(
                self.source.as_ref(),
                u32::from(index),
                id as usize,
            )?
        };
        Ok(Some(Arc::new(page)))
    }
    fn script_paf(&mut self, id: i16) -> io::Result<Option<Arc<lycoris_formats::paf::PafArchive>>> {
        if id <= 0 {
            return Ok(None);
        }
        Ok(
            lycoris_formats::paf::read_archive(self.source.as_ref(), id as u32, 32 * 1024 * 1024)?
                .map(Arc::new),
        )
    }

    fn animation_signal(
        &mut self,
        address: ClipAddress,
        name: &[u8],
        frame: f32,
    ) -> io::Result<Option<f32>> {
        let Some(cache) = self.clip(address)? else {
            return Ok(None);
        };
        let ClipCache {
            bytes,
            parsed,
            scratch,
            ..
        } = cache;
        let fallback;
        let animation = if let Some(parsed) = parsed.as_ref() {
            Some(parsed.animation())
        } else {
            fallback = fas::parse(bytes, SEGMENT_LIMIT, Limits::default())?;
            fallback.as_ref()
        };
        let Some(animation) = animation else {
            return Ok(None);
        };
        let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
        let Some(channel) = animation
            .tracks
            .iter()
            .filter(|track| track.name_bytes() == name)
            .flat_map(|track| &track.channels)
            .find(|channel| channel.is_section_marker())
        else {
            return Ok(None);
        };
        match lycoris_assets::animation::sample_channel(channel, frame, scratch)? {
            lycoris_assets::animation::Sample::Scalar(value) if value.is_finite() => {
                Ok(Some(value))
            }
            _ => Err(io::Error::other("animation signal is not a finite scalar")),
        }
    }

    fn take_visual_map_dependencies(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.pending_visual_maps)
    }

    fn party_experience_threshold(&mut self, group: u8, level: u8) -> io::Result<Option<i32>> {
        let Some(table) = self.load_party_experience_thresholds()? else {
            return Ok(None);
        };
        let index = usize::from(group)
            .checked_mul(99)
            .and_then(|base| base.checked_add(usize::from(level)));
        Ok(index.and_then(|index| table.get(index).copied()))
    }

    fn experience_growth(&mut self, character: u16, level: u8) -> io::Result<Option<[u8; 5]>> {
        if self.experience_growth.is_none() {
            let Some(data) = self.other_data_blob(6)? else {
                return Ok(None);
            };
            if data.len() < 350 * 99 * 5 {
                return Err(invalid("OtherData6 growth table is truncated".into()));
            }
            self.experience_growth = Some(Arc::from(data));
        }
        if character >= 350 || !(1..=99).contains(&level) {
            return Ok(None);
        }
        let at = (usize::from(character) * 99 + usize::from(level) - 1) * 5;
        Ok(self
            .experience_growth
            .as_ref()
            .and_then(|data| data.get(at..at + 5))
            .map(|row| row.try_into().unwrap()))
    }

    fn party_name_sort(&mut self, character: u16) -> io::Result<Option<u16>> {
        let Some(table) = self.load_party_name_sort()? else {
            return Ok(None);
        };
        Ok(table.get(usize::from(character)).copied())
    }

    fn camp_item_sort_keys(&mut self) -> io::Result<Option<Arc<[u16]>>> {
        self.load_camp_item_sort_keys()
    }

    fn prepare_map_load(&mut self, map: u32) -> io::Result<bool> {
        self.resident_maps.retain(|resident| *resident != map);
        self.resident_maps.push(map);
        if self.resident_maps.len() > 4 {
            self.resident_maps.remove(0);
        }
        // Runtime destinations are data, not a fixed route list. Prepare the
        // same complete map-owned set as startup prewarm: rendered landscape,
        // scripts, particles, WorldWind, object animation, FogColor and FSS
        // cameras. In particular this must prepare every map-owned cache;
        // `prepare_map_for_script` may correctly stop after an earlier script
        // lookup even though the scene caches are still absent.
        // This hook runs before Sync, on the simulation thread. Re-taking a
        // folder revision here enumerates every source file twice and stalls
        // ordinary movement while a neighbouring map is being preloaded.
        let report = self.prepare_map_archive(
            map,
            &mut || false,
            lycoris_assets::map_archive::PreparedMapArchive::load_in_session,
        )?;
        let mut missing = Vec::new();
        if !self.landscapes.contains_key(&map) {
            missing.push("landscape");
        } else if self
            .landscapes
            .get(&map)
            .and_then(Option::as_ref)
            .is_some_and(|cache| !cache.field_prepared)
        {
            missing.push("landscape scene binding");
        }
        if !self.map_ground.contains_key(&map) {
            missing.push("native ground archive metadata");
        }
        if !self.map_scripts.contains_key(&map) {
            missing.push("scripts");
        }
        if !self.map_particles.contains_key(&map) {
            missing.push("particles");
        }
        if !self.map_winds.contains_key(&map) {
            missing.push("WorldWind");
        }
        if !self.map_object_animations.contains_key(&map)
            || !self.map_animation_sections.contains_key(&map)
        {
            missing.push("object animation");
        }
        if !self.map_fog_colours.contains_key(&map) {
            missing.push("FogColor");
        }
        if !self.map_rbad.contains_key(&map) {
            missing.push("raw RBAD metadata");
        }
        if !self.map_phase_consumers.contains_key(&map) {
            missing.push("background phase consumers");
        }
        if !self.map_vibration.contains_key(&map) {
            missing.push("background vibration root member7");
        }
        if !self.map_sound.contains_key(&map) {
            missing.push("background sound root member9");
        }
        if !self.scene_cameras.contains_key(&map) {
            missing.push("FSS cameras");
        }
        if !missing.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "map {map} preparation left required caches absent ({}): {}",
                    missing.join(", "),
                    report.notes.join("; ")
                ),
            ));
        }
        Ok(true)
    }

    fn reconcile_map_preparation(
        &mut self,
        resources: &[lycoris_engine::world::MapResource],
        displayed: Option<u32>,
    ) -> io::Result<()> {
        use preparation_service::Priority;
        if self.preparation_client.is_none() {
            return Ok(());
        }
        let mut live: Vec<_> = resources.iter().map(|r| r.map).collect();
        if let Some(map) = displayed {
            if !live.contains(&map) {
                live.push(map);
            }
        }
        if self.preparation_displayed != displayed
            || self
                .preparation_confirmed
                .is_some_and(|m| live.contains(&m))
        {
            self.preparation_confirmed = None;
        }
        self.preparation_displayed = displayed;
        self.retain_live_map_caches(&live);
        let mut interests: Vec<_> = live.iter().map(|map| (*map, Priority::Native)).collect();
        if let Some(map) = self.preparation_confirmed {
            interests.push((map, Priority::Confirmed));
        }
        if let Some(map) = displayed
            && self.map_exits.contains_key(&map)
        {
            if self.preparation_adjacency.as_ref().map(|(m, _)| *m) != Some(map) {
                let candidates = self.prepared_adjacent_map_candidates(map);
                if let Some(client) = &self.preparation_client {
                    client
                        .service
                        .trace("adjacent-candidates", map, candidates.len() as u64);
                    let contacts = self
                        .landscapes
                        .get(&map)
                        .and_then(Option::as_ref)
                        .map(|c| c.exit_contacts);
                    if let Some(exits) = self.map_exits.get(&map) {
                        for (index, exit) in exits.iter().enumerate() {
                            use lycoris_engine::field_transition::{
                                PreloadExclusion, preload_exclusion,
                            };
                            if exit.destination != 0
                                && let Some(reason) = preload_exclusion(exits, index, contacts)
                            {
                                client.service.trace(
                                    match reason {
                                        PreloadExclusion::NoContact => "adjacent-no-contact",
                                        PreloadExclusion::ConstantFalse => {
                                            "adjacent-constant-false"
                                        }
                                        PreloadExclusion::Shadowed => "adjacent-shadowed",
                                    },
                                    map,
                                    u64::from(exit.destination),
                                );
                            }
                        }
                    }
                }
                self.preparation_adjacency = Some((map, candidates));
            }
            for &destination in &self.preparation_adjacency.as_ref().unwrap().1 {
                if !interests.iter().any(|(m, _)| *m == destination) {
                    interests.push((destination, Priority::Adjacent));
                    if interests.len() >= preparation_service::MAX_QUEUE {
                        break;
                    }
                }
            }
        }
        if self.preparation_interests != interests {
            for &map in &live {
                if self.map_bundle_ready(map) {
                    self.preparation_client
                        .as_ref()
                        .unwrap()
                        .seed(map_preparation::PreparedMapBundle::snapshot(self, map))?;
                }
            }
            self.preparation_client
                .as_ref()
                .unwrap()
                .reconcile(&interests)?;
            self.preparation_interests = interests;
        }
        Ok(())
    }

    fn require_displayed_map(&mut self, map: u32) -> io::Result<()> {
        use preparation_service::{Answer, Priority};
        let Some(client) = self.preparation_client.as_ref() else {
            return self.prepare_map_load(map).map(|_| ());
        };
        if self.map_bundle_ready(map) {
            return Ok(());
        }
        let bundle = match client.request(map, Priority::Native)? {
            Answer::Ready(bundle) => bundle,
            Answer::Unavailable(reason) => return Err(io::Error::other(reason)),
            Answer::Pending | Answer::Deferred => {
                self.preparation_held = true;
                client.wait(map)?
            }
        };
        bundle.as_ref().clone().install(self)
    }

    fn poll_map_preparation(
        &mut self,
        resource: lycoris_engine::world::MapResource,
        wait: bool,
    ) -> io::Result<lycoris_engine::world::MapPreparation> {
        use lycoris_engine::world::MapPreparation;
        use preparation_service::{Answer, Priority};
        let Some(client) = self.preparation_client.as_ref() else {
            return self
                .prepare_map_load(resource.map)
                .map(|_| MapPreparation::Ready);
        };
        if self.map_bundle_ready(resource.map) {
            return Ok(MapPreparation::Ready);
        }
        let bundle = match client.request(resource.map, Priority::Native)? {
            Answer::Ready(bundle) => bundle,
            Answer::Unavailable(reason) => return Err(io::Error::other(reason)),
            Answer::Pending | Answer::Deferred if wait => {
                self.preparation_held = true;
                let started = std::time::Instant::now();
                let bundle = client.wait(resource.map)?;
                client.service.trace(
                    "replay-host-wait-us",
                    resource.map,
                    started.elapsed().as_micros() as u64,
                );
                bundle
            }
            Answer::Pending | Answer::Deferred => return Ok(MapPreparation::Pending),
        };
        let started = std::time::Instant::now();
        bundle.as_ref().clone().install(self)?;
        if !self.map_bundle_ready(resource.map) {
            return Err(io::Error::other("map bundle incomplete after install"));
        }
        self.preparation_client.as_ref().unwrap().service.trace(
            "install-us",
            resource.map,
            started.elapsed().as_micros() as u64,
        );
        Ok(MapPreparation::Ready)
    }

    fn owns_map_readiness(&self) -> bool {
        true
    }

    fn reset_map_preparation(&mut self) {
        for cache in self.landscapes.values_mut().flatten() {
            cache.reset_runtime();
        }
        self.preparation_held = false;
        self.preparation_adjacency = None;
        if let Some(old) = self.preparation_client.take() {
            let service = old.service.clone();
            drop(old);
            if let Some(revision) = &self.source_revision {
                self.preparation_client = Some(service.client(revision));
            }
            self.preparation_interests.clear();
            self.preparation_confirmed = None;
            self.preparation_displayed = None;
        }
    }

    fn take_map_preparation_hold(&mut self) -> bool {
        std::mem::take(&mut self.preparation_held)
    }

    fn hint_map_preparation(&mut self, map: Option<u32>, tick: u64) -> io::Result<()> {
        if let Some(client) = &self.preparation_client {
            self.preparation_confirmed = map;
            if let Some(map) = map {
                client.service.trace("warp-confirm-tick", map, tick);
                let _ = client.request(map, preparation_service::Priority::Confirmed)?;
            }
            self.preparation_interests.clear();
        }
        Ok(())
    }
    fn map_preparation_admitted(
        &mut self,
        resource: lycoris_engine::world::MapResource,
        tick: u64,
    ) {
        if let Some(client) = &self.preparation_client {
            client
                .service
                .trace("native-request-serial", resource.map, resource.serial);
            client
                .service
                .trace("native-epoch", resource.map, client.epoch);
            client
                .service
                .trace("native-ready-tick", resource.map, tick);
        }
    }

    fn landscape_group_exists(&mut self, map: u32, kind: u8, id: u8) -> io::Result<Option<bool>> {
        let Some(prepared) = self.landscapes.get(&map) else {
            return Ok(None); // map preparation has not resolved this owner
        };
        let Some(cache) = prepared else {
            return Ok(Some(false));
        };
        let landscape =
            lycoris_formats::rlf::parse(&cache.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        let found = lycoris_assets::landscape::group_header_index(&landscape.groups, kind, id);
        Ok(Some(found.is_some()))
    }

    fn background_node_exists(&mut self, map: u32, name: &[u8; 16]) -> io::Result<Option<bool>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None); // no prepared scene-node answer
        };
        Ok(Some(
            table
                .background_nodes
                .as_ref()
                .is_some_and(|nodes| nodes.contains(name)),
        ))
    }

    fn background_root_position_target(
        &mut self,
        map: u32,
    ) -> io::Result<Option<lycoris_engine::world::background_vibration::RootPositionTarget>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None);
        };
        match table.background_nodes.as_ref() {
            Some(nodes) => nodes.root_position_target().map(Some),
            None => Ok(Some(
                lycoris_engine::world::background_vibration::RootPositionTarget::Missing,
            )),
        }
    }

    fn background_visibility_tree(
        &mut self,
        map: u32,
    ) -> io::Result<Option<Arc<lycoris_engine::background::VisibilityTree>>> {
        Ok(self
            .scene_cameras
            .get(&map)
            .and_then(|table| table.background_nodes.as_ref())
            .and_then(background_nodes::Nodes::visibility_tree))
    }

    fn background_node_inputs(
        &mut self,
        map: u32,
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        state: &mut lycoris_engine::world::BackgroundPoseState,
    ) -> io::Result<Option<lycoris_engine::background::VisibilityInputs>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None);
        };
        let Some(nodes) = &table.background_nodes else {
            return Ok(None);
        };
        nodes
            .visibility_inputs(
                &mut self.background_node_sampler,
                map,
                frame,
                day,
                objects,
                state,
            )
            .map(Some)
    }

    fn camera_animation_spans(
        &mut self,
        map: u32,
        name: lycoris_engine::world::camera::SceneCameraName,
    ) -> io::Result<Option<Vec<f32>>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None); // no prepared FAS answer
        };
        let Some(bytes) = table.animation.as_deref() else {
            return Ok(Some(Vec::new()));
        };
        let Some(animation) = fas::parse(bytes, SEGMENT_LIMIT, Limits::default())? else {
            return Ok(Some(Vec::new()));
        };
        let Some(base) =
            lycoris_assets::camera::requested_camera_name(u32::from(name.selector), name.cut)
        else {
            return Ok(Some(Vec::new()));
        };
        let mut wanted = base.to_vec();
        if name.target {
            wanted.extend_from_slice(b"Target");
        }
        // Each attached channel of the object's track is one SAF controller
        // entry; its frame count is last key time - first, 0 below two keys.
        Ok(Some(
            animation
                .tracks
                .iter()
                .filter(|track| track.name_bytes() == wanted.as_slice())
                .flat_map(|track| track.channels.iter())
                .filter(|channel| channel.class.is_some() && !channel.keys.is_empty())
                .map(|channel| {
                    let times = channel.keys.times();
                    match (times.first(), times.last()) {
                        (Some(&first), Some(&last)) if times.len() >= 2 => {
                            lycoris_engine::camera_runtime::r5900::sub(last, first)
                        }
                        _ => 0.0,
                    }
                })
                .collect(),
        ))
    }

    /// The single-value store for the camera animation. The background SAF's
    /// interleave byte stays 0 (only cloning writes it), and its apply-once
    /// latch is set: camera and target selection clear it only right before
    /// their own store at frame 0 or the rail frame, which sets it again, and
    /// no scene object is bound before one of them. So once-only entries skip
    /// and the rest store in list order.
    fn camera_animation_values(
        &mut self,
        map: u32,
        name: lycoris_engine::world::camera::SceneCameraName,
        frame: f32,
        controller: lycoris_engine::camera_runtime::SafControllerFields,
    ) -> io::Result<Option<lycoris_engine::camera_runtime::AnimationValues>> {
        self.camera_saf_values(map, name, frame, true, false, controller, None)
    }

    fn camera_selection_values(
        &mut self,
        map: u32,
        name: lycoris_engine::world::camera::SceneCameraName,
        frame: f32,
        controller: lycoris_engine::camera_runtime::SafControllerFields,
    ) -> io::Result<Option<lycoris_engine::camera_runtime::AnimationValues>> {
        self.camera_saf_values(map, name, frame, true, true, controller, None)
    }

    fn camera_background_values(
        &mut self,
        map: u32,
        name: lycoris_engine::world::camera::SceneCameraName,
        frame: f32,
        controller: lycoris_engine::camera_runtime::SafControllerFields,
        parent_208: Option<lycoris_engine::camera_runtime::ObjectParent>,
    ) -> io::Result<Option<lycoris_engine::camera_runtime::AnimationValues>> {
        self.camera_saf_values(map, name, frame, false, false, controller, parent_208)
    }

    /// The record's target node (record +4): its authored local with the
    /// non-script-only channels the background pass stores at the map `frame`,
    /// and the name the target lookup would build for it, if any.
    fn camera_scene_authored_look(
        &mut self,
        map: Option<u32>,
        selector: u8,
        cut: u32,
        frame: f32,
    ) -> io::Result<Option<lycoris_engine::world::camera::AuthoredLook>> {
        use lycoris_engine::world::camera::{AuthoredLook, SceneCameraName};
        let Some(map) = map else { return Ok(None) };
        let Some(name) = lycoris_assets::camera::requested_camera_name(u32::from(selector), cut)
        else {
            return Ok(None);
        };
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None);
        };
        let authored = Self::decode_scene_cameras(&table.scene, None, true, frame)?;
        let Some(entry) = authored
            .iter()
            .find(|entry| scene_camera_name_equals(&entry.name, &name))
        else {
            return Ok(None);
        };
        if !entry.has_target {
            return Ok(Some(AuthoredLook::Zero));
        }
        let Some(mut object) = entry.target_local_object.or_else(|| {
            entry
                .target_position
                .map(|position| lycoris_engine::camera_runtime::SceneObject {
                    position,
                    basis: None,
                    posture: None,
                    ..Default::default()
                })
        }) else {
            return Ok(None);
        };
        let target_name = entry.target_name.unwrap_or([0; CAMERA_NAME_BYTES]);
        let end = target_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(target_name.len());
        let track = &target_name[..end];
        if !track.is_empty() {
            if let Some(values) =
                // No pass state reaches this look: the controller's fields
                // count as unwritten.
                self.camera_saf_values_named(
                    map,
                    Some(track),
                    true,
                    frame,
                    false,
                    false,
                    Default::default(),
                    None,
                )?
            {
                values.apply(&mut object, None);
            }
        }
        // The target lookup reaches only a "<template>NNTarget" name: it
        // patches bytes 7 and 8 with cut / 10 + '0' and cut % 10 + '0', and cut
        // 0 answers the system's own target instead.
        let reached = (0..4u8).find_map(|selector| {
            if track.len() != 15 || &track[9..] != b"Target" {
                return None;
            }
            let ones = track[8].checked_sub(b'0').filter(|ones| *ones <= 9)?;
            let cut = u32::from(track[7].wrapping_sub(b'0')) * 10 + u32::from(ones);
            let base = lycoris_assets::camera::requested_camera_name(u32::from(selector), cut)?;
            (base.as_slice() == &track[..9]).then_some(SceneCameraName {
                selector,
                cut,
                target: true,
            })
        });
        Ok(Some(AuthoredLook::Node {
            name: reached,
            object,
        }))
    }

    fn background_node_matrix(
        &mut self,
        map: u32,
        name: &[u8; 16],
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        state: &mut lycoris_engine::world::BackgroundPoseState,
    ) -> io::Result<Option<lycoris_engine::dynamics::Matrix>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None);
        };
        let Some(nodes) = &table.background_nodes else {
            return Ok(None);
        };
        nodes.sample(
            &mut self.background_node_sampler,
            map,
            name,
            frame,
            day,
            objects,
            state,
        )
    }

    fn background_node_worlds(
        &mut self,
        map: u32,
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        state: &mut lycoris_engine::world::BackgroundPoseState,
    ) -> io::Result<Option<Vec<Option<lycoris_engine::dynamics::Matrix>>>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None);
        };
        let Some(nodes) = &table.background_nodes else {
            return Ok(None);
        };
        nodes
            .sample_worlds(
                &mut self.background_node_sampler,
                map,
                frame,
                day,
                objects,
                state,
            )
            .map(Some)
    }

    fn map_dynamics_world(
        &mut self,
        map: u32,
    ) -> io::Result<Option<Arc<lycoris_engine::dynamics::tables::WorldNodes>>> {
        // Map preparation builds the tree's answer; a Run never reads the
        // archive for it, and asks again until the map is prepared.
        let Some(table) = self.scene_cameras.get(&map) else {
            return Err(io::ErrorKind::WouldBlock.into());
        };
        match &table.background_nodes {
            Some(nodes) => nodes.dynamics_world(),
            None => Ok(None),
        }
    }

    fn map_dynamics_world_matrices(
        &mut self,
        map: u32,
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        state: &mut lycoris_engine::world::BackgroundPoseState,
    ) -> io::Result<Option<Vec<Option<lycoris_engine::dynamics::Matrix>>>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None);
        };
        let Some(nodes) = &table.background_nodes else {
            return Ok(None);
        };
        nodes
            .sample_dynamics_world(
                &mut self.background_node_sampler,
                map,
                frame,
                day,
                objects,
                state,
            )
            .map(Some)
    }

    fn background_node_class(&mut self, map: u32, name: &[u8; 16]) -> io::Result<Option<(u8, u8)>> {
        Ok(self
            .scene_cameras
            .get(&map)
            .and_then(|table| table.background_nodes.as_ref())
            .and_then(|nodes| nodes.class(name)))
    }

    fn background_node_locals(
        &mut self,
        map: u32,
        name: &[u8; 16],
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        state: &mut lycoris_engine::world::BackgroundPoseState,
    ) -> io::Result<Option<lycoris_formats::ssf::TransformChannels>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None);
        };
        let Some(nodes) = &table.background_nodes else {
            return Ok(None);
        };
        nodes.object_locals(
            &mut self.background_node_sampler,
            map,
            name,
            frame,
            day,
            objects,
            state,
        )
    }

    fn background_node_positions(
        &mut self,
        map: u32,
        nodes: &[u32],
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        state: &mut lycoris_engine::world::BackgroundPoseState,
    ) -> io::Result<Option<Vec<[f32; 3]>>> {
        let Some(table) = self.scene_cameras.get(&map) else {
            return Ok(None);
        };
        let Some(background) = &table.background_nodes else {
            return Ok(None);
        };
        background.object_positions(
            &mut self.background_node_sampler,
            map,
            nodes,
            frame,
            day,
            objects,
            state,
        )
    }

    fn map_animation_section(
        &mut self,
        map: u32,
        name: &[u8],
        frame: f32,
    ) -> io::Result<Option<f32>> {
        match self.map_animation_sections.get_mut(&map) {
            Some(Some(sections)) => sections.sample(name, frame),
            Some(None) => Ok(None),
            None => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} section controllers not prepared"),
            )),
        }
    }
    fn map_display_pack(
        &mut self,
        map: u32,
    ) -> io::Result<Option<Arc<lycoris_engine::world::map_display::Pack>>> {
        Ok(self.map_object_displays.get(&map).cloned().flatten())
    }
    fn map_object_animation_pack(
        &mut self,
        map: u32,
    ) -> io::Result<Option<Arc<lycoris_engine::world::map_object_animation::Pack>>> {
        self.map_object_animations
            .get(&map)
            .cloned()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    format!("map {map} object animation metadata not prepared"),
                )
            })
    }
    fn map_wind_pack(
        &mut self,
        map: u32,
    ) -> io::Result<Option<Arc<lycoris_engine::world::world_wind::MapWindPack>>> {
        // prepare_map shares discovery's archive read and owns this answer.
        // A Run never opens VFS or reparses the archive to repair a missing cache.
        self.map_winds.get(&map).cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} WorldWind data not prepared"),
            )
        })
    }
    fn sample_map_wind(
        &mut self,
        pack: &lycoris_engine::world::world_wind::MapWindPack,
        frame: Option<f32>,
        day: f32,
        locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        euler: &mut [f32; 3],
        winds: &mut [lycoris_engine::world::world_wind::WorldWind],
    ) -> io::Result<()> {
        world_wind::sample(
            &mut self.map_wind_sampler,
            pack,
            frame,
            day,
            locals,
            euler,
            winds,
        )
    }

    fn sample_map_wind_with_root(
        &mut self,
        pack: &lycoris_engine::world::world_wind::MapWindPack,
        frame: Option<f32>,
        day: f32,
        locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        euler: &mut [f32; 3],
        winds: &mut [lycoris_engine::world::world_wind::WorldWind],
        root: Option<lycoris_engine::world::background_vibration::RootPosition>,
    ) -> io::Result<()> {
        world_wind::sample_with_position(
            &mut self.map_wind_sampler,
            pack,
            frame,
            day,
            locals,
            euler,
            winds,
            root.map(|root| (root.node, root.position)),
        )
    }
    fn field_action_present(
        &mut self,
        disk: DiskIndex,
        set: u32,
        motion: u8,
    ) -> io::Result<Option<bool>> {
        self.field_motion
            .action(self.source.as_ref(), disk, set, motion)
    }

    fn field_motion_presence(
        &mut self,
        disk: DiskIndex,
        set: u32,
        group: u8,
    ) -> io::Result<Option<u8>> {
        self.field_motion
            .presence(self.source.as_ref(), disk, set, group)
    }

    fn particle_cache_stats(&self) -> Option<lycoris_engine::world::ParticleCacheStats> {
        let counts = self.counts();
        Some(lycoris_engine::world::ParticleCacheStats {
            maps: counts.map_particles_cached,
            active_bytes: counts.map_particle_active_bytes,
            evictable_bytes: counts.map_particle_evictable_bytes,
        })
    }

    fn parsed_clip_cache_stats(&self) -> Option<lycoris_engine::world::ParsedClipCacheStats> {
        Some(lycoris_engine::world::ParsedClipCacheStats {
            retained_bytes: self.parsed_clip_bytes as u64,
            clips: self.parsed_clip_count,
            fallbacks: self.parsed_clip_fallbacks,
            allocation_refusals: self.parsed_clip_allocation_refusals,
            budget_bytes: self.parsed_clip_budget as u64,
        })
    }

    fn script_file_status(
        &mut self,
        file: i32,
    ) -> io::Result<Option<lycoris_engine::world::script_files::Readiness>> {
        use lycoris_engine::world::script_files::Readiness;
        // The lookup completes synchronously. An absent span cannot become ready by polling.
        Ok(self.script_file_ready(file)?.map(|ready| {
            if ready {
                Readiness::Ready
            } else {
                Readiness::Missing
            }
        }))
    }

    fn script_file_ready(&mut self, file: i32) -> io::Result<Option<bool>> {
        if file < 0 {
            return Ok(Some(false));
        }
        let high = file & 0x8000 != 0;
        let number = (file & 0x7fff) as u32;
        let Self { source, files, .. } = self;
        Ok(Some(files.file_ready(source.as_ref(), high, number)?))
    }

    fn event_script(&mut self, file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        if file < 0 {
            self.event_script_misses += 1;
            return Ok(None);
        }
        let high = file & 0x8000 != 0;
        let number = (file & 0x7fff) as u32;
        let found = self.payload(high, number, script)?;
        if let Some(payload) = &found {
            self.admit_event(file, script, Arc::clone(payload))?;
            self.event_script_hits += 1;
        } else {
            self.event_script_misses += 1;
        }
        Ok(found)
    }

    fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        let Some(table) = self.map_table(map)? else {
            self.map_script_misses += 1;
            return Ok(None);
        };
        let found = kods_member(&table, script)?;
        if found.is_some() {
            self.map_script_hits += 1;
        } else {
            self.map_script_misses += 1;
        }
        Ok(found)
    }

    /// The trigger-map table's row for this event, read from
    /// `data/trigger_maps.tsv` through [`crate::trigger_maps`].
    ///
    /// It is a static reading of the shipped scripts, generated from
    /// the generated catalog; no disc read happens here.
    /// Disk-187 files (the high-bit table) are in-battle scripts and are not in
    /// the analysis, so they answer nothing.
    fn trigger_map_entry(
        &mut self,
        file: i32,
        script: u32,
    ) -> io::Result<Option<lycoris_engine::trigger_entry::TriggerMapEntry>> {
        if file < 0 || file & 0x8000 != 0 {
            return Ok(None);
        }
        let Ok(file) = u32::try_from(file) else {
            return Ok(None);
        };
        let Some(row) = crate::trigger_maps::table().get(file, script).cloned() else {
            return Ok(None);
        };
        // The session is about to enter this map before its first Run, so its
        // answers must already be resident: the same three caches
        // `prepare_map_for_script` fills for a discovered mode-3 start, filled
        // here because discovery cannot see this map — no command in the
        // event's own script names it. Preparation happens here, outside any
        // Run, which is where the `EventAssets` contract puts disc reads.
        if let Some(map) = row.map {
            let report = self.prepare_map_for_script(map, || false)?;
            self.trigger_map_prewarm.merge(report);
            if !self.pending_visual_maps.contains(&map) {
                self.pending_visual_maps.push(map);
            }
        }
        Ok(Some(row))
    }

    fn preload_field_weapon(&mut self, entity: u16) -> io::Result<bool> {
        let Some(file) = lycoris_engine::placement::character_file(u32::from(entity), self.build)
        else {
            return Ok(false);
        };
        Ok(self.model_chain_for(file.disk, Some(1))?.is_some())
    }

    fn map_exit_records(
        &mut self,
        map: u32,
    ) -> io::Result<Vec<lycoris_engine::field_transition::ExitRecord>> {
        if let Some(records) = self.map_exits.get(&map) {
            return Ok(records.clone());
        }
        let archive = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            self.source.as_ref(),
            map,
            DEFAULT_READ_LIMIT as usize,
        )?;
        let records = match archive
            .as_ref()
            .map(|archive| archive.decode_attachment(1, DECODE_LIMIT))
            .transpose()?
            .flatten()
        {
            Some(bytes) => lycoris_engine::field_transition::decode_exit_records(&bytes)?,
            None => Vec::new(),
        };
        if self.map_exits.len() >= 32
            && let Some(oldest) = self.map_exits.keys().next().copied()
        {
            self.map_exits.remove(&oldest);
        }
        self.map_exits.insert(map, records.clone());
        Ok(records)
    }

    fn map_stand_position(
        &mut self,
        map: u32,
        index: u32,
    ) -> io::Result<Option<lycoris_engine::trigger_entry::StandPose>> {
        let Some(cache) = self.landscape(map)? else {
            return Ok(None);
        };
        let landscape = rlf::parse(&cache.bytes, LANDSCAPE_GROUPS, usize::MAX)?;
        let Some(stands) = landscape.stand_table else {
            return Ok(None);
        };
        let Some(count) = stands
            .get(..4)
            .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
        else {
            return Ok(None);
        };
        if index >= count {
            return Ok(None);
        }
        let Ok(offset) = usize::try_from(index) else {
            return Ok(None);
        };
        let Some(record) = stands
            .get(8..)
            .and_then(|records| records.get(offset * 12..offset * 12 + 12))
        else {
            return Ok(None);
        };
        let lane = |at: usize| -> i16 {
            i16::from_le_bytes([
                record.get(at).copied().unwrap_or_default(),
                record.get(at + 1).copied().unwrap_or_default(),
            ])
        };
        let scale = f32::from_bits(lycoris_engine::trigger_entry::STAND_ROTATION_SCALE_BITS);
        Ok(Some(lycoris_engine::trigger_entry::StandPose {
            authored: [f32::from(lane(0)), f32::from(lane(2)), f32::from(lane(4))],
            rotation: [
                f32::from(lane(6)) * scale,
                f32::from(lane(8)) * scale,
                f32::from(lane(10)) * scale,
            ],
            // `lh` then `andi 0x8000`: the sign bit of the first rotation lane.
            empty: lane(6) as u16 & 0x8000 != 0,
        }))
    }

    fn chara_put_groups(&mut self) -> io::Result<Option<Arc<[u8]>>> {
        if self.chara_put_groups.is_none() {
            let disk = DiskIndex(182);
            let size = self.source.size(disk)?;
            if size > DECODE_LIMIT as u64 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "chara-put group file exceeds preparation limit",
                ));
            }
            let bytes = self.source.read_range(disk, 0, size)?;
            let bytes = if matches!(bytes.get(..3), Some(b"SLZ" | b"SLE")) {
                lycoris_formats::slz::decode_chain(&bytes, DECODE_LIMIT, SEGMENT_LIMIT)?
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "empty chara-put group file")
                    })?
            } else {
                bytes
            };
            self.chara_put_groups = Some(Arc::from(bytes));
        }
        Ok(self.chara_put_groups.clone())
    }
    fn person_schedule_assets(
        &mut self,
    ) -> io::Result<Option<Arc<lycoris_engine::person::ScheduleAssets>>> {
        if self.person_schedule_assets.is_none() {
            let data =
                lycoris_formats::schedule::ScheduleData::load(self.source.as_ref(), DECODE_LIMIT)?;
            let mut pack = lycoris_engine::person::ScheduleAssets::default();
            let mut selection_payloads = std::collections::BTreeMap::<usize, Arc<[u8]>>::new();
            for entry in data.select_scripts()? {
                let payload = selection_payloads
                    .entry(entry.canonical)
                    .or_insert_with(|| Arc::from(entry.payload))
                    .clone();
                pack.selection.insert(entry.number as u32, payload);
            }
            for block in data.blocks() {
                if let Some(person) = data.person_block(block.person)? {
                    let payloads: Vec<Arc<[u8]>> = person
                        .payloads()
                        .iter()
                        .map(|bytes| Arc::from(bytes.as_slice()))
                        .collect();
                    for entry in &person.numbers {
                        if let Some(payload) = payloads.get(entry.payload) {
                            pack.lists.insert(
                                (person.person as u16, entry.number as u16),
                                payload.clone(),
                            );
                        }
                    }
                }
            }
            self.person_schedule_assets = Some(Arc::new(pack));
        }
        Ok(self.person_schedule_assets.clone())
    }
    fn person_act_script(
        &mut self,
        _character: u16,
        _variant: u16,
        _member: u8,
        _script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.person_misses += 1;
        Ok(None)
    }

    fn person_act_script_for_action(
        &mut self,
        character: u16,
        _variant: u16,
        action: u16,
        member: u8,
        script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let Some(file) =
            lycoris_engine::placement::character_file(u32::from(character), self.build)
        else {
            self.person_misses += 1;
            return Ok(None);
        };
        let key = (file.disk.0, action, member, script);
        if !self.action_scripts.contains_key(&key) {
            let text = format!("{}#7.{action}", file.disk.0);
            let address = text.parse::<vfs::Address>()?;
            let source = self.source.as_ref();
            let mut reader = match self.datacenter.take() {
                Some(center) => vfs::Vfs::with_center(source, DECODE_LIMIT, center),
                None => vfs::Vfs::new(source, DECODE_LIMIT),
            };
            let bytes = Self::read_character_vfs(&self.packing_files, &mut reader, &address);
            self.datacenter = reader.into_center();
            let resolved = match bytes {
                Ok(bytes) if bytes.is_empty() => None,
                Ok(bytes) => {
                    let Some(member_bytes) = kods_member_slice(&bytes, u32::from(member))? else {
                        self.action_scripts.insert(key, None);
                        self.person_misses += 1;
                        return Ok(None);
                    };
                    match script {
                        Some(script) => kods_member(member_bytes, script)?,
                        None if member_bytes.get(..4) == Some(b"EVD\x01") => {
                            Some(Arc::from(member_bytes))
                        }
                        None => None,
                    }
                }
                Err(error)
                    if error.kind() == io::ErrorKind::InvalidInput
                        && matches!(
                            error.to_string().as_str(),
                            "missing datacenter region"
                                | "missing datacenter entry"
                                | "missing internal Kods slot"
                        ) =>
                {
                    None
                }
                Err(error) => return Err(error),
            };
            self.action_scripts.insert(key, resolved);
        }
        let resolved = self.action_scripts.get(&key).cloned().flatten();
        if resolved.is_none() {
            self.person_misses += 1;
        }
        Ok(resolved)
    }

    fn package_facts(&mut self, disk: DiskIndex) -> io::Result<Option<PackageFacts>> {
        self.package_facts_for(disk, None)
    }

    fn package_facts_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<PackageFacts>> {
        let key: ModelKey = (disk.0, selector);
        if let Some(entry) = self.packages.get(&key) {
            if entry.is_some() {
                self.package_hits += 1;
            } else {
                self.package_misses += 1;
            }
            return Ok(*entry);
        }
        let classification = catalog::classify(disk, self.build);
        let Self {
            source,
            datacenter,
            packing_files,
            ..
        } = self;
        let source = source.as_ref();
        // One reader, holding the session's one datacenter, for both halves of
        // this lookup: the kind-0 entry walk and the `CharaAttrData` read. It
        // is handed back below so the next lookup starts from it.
        let mut reader = match datacenter.take() {
            Some(center) => vfs::Vfs::with_center(source, DECODE_LIMIT, center),
            None => vfs::Vfs::new(source, DECODE_LIMIT),
        };

        let mut look = None;
        let mut model_slot = None;

        let facts = classification.id_in_category.and_then(|_entity| {
            let slot = Self::kind_zero_entry(source, reader.center().ok()?, disk, selector)?;
            model_slot = u32::try_from(slot).ok();
            let address: vfs::Address = format!("{}#0.{slot}/0~0", disk.0).parse().ok()?;
            let block = Self::read_character_vfs(packing_files, &mut reader, &address).ok()?;

            look = LookAttributes::from_chara_attr(&block)
                .ok()
                .map(|attributes| LookFacts {
                    attributes,
                    eye_enabled: block.get(0x0a).copied().unwrap_or(0) & 1 != 0,
                    default_rotation_speed: block
                        .get(0x0c..0x10)
                        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
                        .map(f32::from_le_bytes),
                    movement_angle_limit: block
                        .get(0x10..0x14)
                        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
                        .map(f32::from_le_bytes),
                    interaction_bounds: block.get(0x92..0x9c).map(|bytes| {
                        let lane = |offset: usize| {
                            f32::from(i16::from_le_bytes([bytes[offset], bytes[offset + 1]]))
                        };
                        lycoris_engine::actors::InteractionBounds {
                            radius: lane(0),
                            min_y: lane(2),
                            max_y: lane(4),
                            offset_x: lane(6),
                            offset_z: lane(8),
                        }
                    }),
                    landscape_follow: block.get(0x08).copied().unwrap_or(0) & 0x08 != 0,
                    collision_attribute: block
                        .get(0x60..0x64)
                        .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
                        .map_or(0, u32::from_le_bytes),

                    bustup: lycoris_engine::message::bustup::BustupOffsets::from_chara_attr(&block),
                });
            let attributes = catalog::chara_attr_data(&block)?;
            Some(PackageFacts {
                present: true,
                attributes: lycoris_engine::actors::AttributeFacts {
                    face_morph: attributes.face_morph,
                    attach_flag: attributes.attach_flag,
                    eye_control: attributes.eye_control,
                    expressions: attributes.chrfm.map_or(0, |table| table.expressions),

                    ground_effect: block[0x08] & 0x10 != 0,
                    ground_sound_flags: block[0x0B],
                    option_class: block[0x09] & 0x10 != 0,
                    body_slope: block[0x09] & 0x40 != 0,
                    weight_index: ((u16::from_le_bytes([block[0x0A], block[0x0B]]) >> 6) & 15)
                        as u8,
                    effect_root_sync: block[0x0A] & 0x10 != 0,
                },
            })
        });
        *datacenter = reader.into_center();
        self.packages.insert(key, facts);
        self.look.insert(key, look);
        self.model_slots.insert(key, model_slot);
        if let Some(slot) = model_slot {
            self.model_addresses
                .insert(key, (slot, format!("{}#0.{slot}/1~0", disk.0)));
        }
        if facts.is_some() {
            self.package_hits += 1;
        } else {
            self.package_misses += 1;
        }
        Ok(facts)
    }

    /// The head-look and collision half of the same `RCAD` block, cached beside
    /// [`EventAssets::package_facts`]'s answer.
    fn look_facts(&mut self, disk: DiskIndex) -> io::Result<Option<LookFacts>> {
        self.look_facts_for(disk, None)
    }

    /// [`EventAssets::look_facts`] for one model: the same `RCAD` block the
    /// selector's own kind-0 entry carries.
    fn look_facts_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<LookFacts>> {
        let key: ModelKey = (disk.0, selector);
        if !self.look.contains_key(&key) {
            let _ = self.package_facts_for(disk, selector)?;
        }
        let answer = self.look.get(&key).copied().flatten();
        if answer.is_some() {
            self.look_hits += 1;
        } else {
            self.look_misses += 1;
        }
        Ok(answer)
    }

    fn camera_walk_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<lycoris_engine::character_display::CharacterWalk>> {
        let key: ModelKey = (disk.0, selector);
        if !self.model_slots.contains_key(&key) {
            let _ = self.package_facts_for(disk, selector)?;
        }
        if let Some(entry) = self.camera_walks.get(&key) {
            return Ok(*entry);
        }
        let Some(slot) = self.model_slots.get(&key).copied().flatten() else {
            return Ok(None);
        };
        let collision_address: vfs::Address = format!("{}#0.{slot}/2~0", disk.0)
            .parse()
            .map_err(io::Error::other)?;
        let collision = self.read_character(&collision_address)?;
        // The model chain is the one model_chain_for already decoded for the
        // node tree, not a second decode of the same member.
        let Some(model) = self.model_chain_for(disk, selector)? else {
            self.camera_walks.insert(key, None);
            return Ok(None);
        };
        let walk = character_walk(model, &collision);
        self.camera_walks.insert(key, walk);
        Ok(walk)
    }

    fn face_facts(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<FaceFacts>> {
        let key: ModelKey = (disk.0, selector);
        if let Some(entry) = self.faces.get(&key) {
            return Ok(entry.clone());
        }
        // The `RCAD` block is resolved by the same walk `package_facts_for`
        // performs, so its cached model slot is reused rather than re-walked.
        let _ = self.package_facts_for(disk, selector)?;
        let slot = self.model_slots.get(&key).copied().flatten();
        let answer = slot.and_then(|slot| {
            let source = self.source.as_ref();
            let mut reader = vfs::Vfs::new(source, DECODE_LIMIT);
            let attr: vfs::Address = format!("{}#0.{slot}/0~0", disk.0).parse().ok()?;
            let block = Self::read_character_vfs(&self.packing_files, &mut reader, &attr).ok()?;
            // The expression control binds the morph targets and draws the
            // first blink interval only when RCAD+0x09 bit 7 names a CHRFM
            // table. Without one it builds nothing, so morph targets alone are
            // no face.
            let table = FaceTable::from_chara_attr(&block).ok().flatten()?;
            let chain_address: vfs::Address = format!("{}#0.{slot}/1~0", disk.0).parse().ok()?;
            let package =
                Self::read_character_vfs(&self.packing_files, &mut reader, &chain_address).ok()?;
            Some(FaceFacts {
                table: Some(Arc::new(table)),
                morph_ids: morph_target_ids(&package),
                texture_order: TextureOrderFaces::default(),
            })
        });
        self.faces.insert(key, answer.clone());
        Ok(answer)
    }

    /// Every `(disk, selector)` this provider resolved, with the kind-0 entry
    /// the datacenter walk landed on and the model chain's address.
    fn model_packages(&self) -> Vec<lycoris_engine::actors::ModelPackage> {
        self.model_addresses
            .iter()
            .map(
                |(&(disk, selector), (entry, address))| lycoris_engine::actors::ModelPackage {
                    disk,
                    selector,
                    entry: *entry,
                    address: address.clone(),
                },
            )
            .collect()
    }

    fn message_packet(
        &mut self,
        mode: lycoris_engine::message::AttachMode,
        file: i32,
        script: u32,
        map: Option<u32>,
        _character: (u16, u16),
        packet: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let Some(container) = self.message_container(mode, file, script, map)? else {
            self.packet_misses += 1;
            return Ok(None);
        };
        let answer =
            message_asset_from_rmf(&container, packet, self.build)?.map(|asset| asset.packet);
        if answer.is_some() {
            self.packet_hits += 1;
        } else {
            self.packet_misses += 1;
        }
        Ok(answer)
    }

    fn message_resource(
        &mut self,
        mode: lycoris_engine::message::AttachMode,
        file: i32,
        script: u32,
        map: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.message_container(mode, file, script, map)
    }

    fn message_asset(
        &mut self,
        mode: lycoris_engine::message::AttachMode,
        file: i32,
        script: u32,
        map: Option<u32>,
        _character: (u16, u16),
        packet: u16,
    ) -> io::Result<Option<lycoris_engine::message::MessageAsset>> {
        let Some(container) = self.message_container(mode, file, script, map)? else {
            self.packet_misses += 1;
            return Ok(None);
        };
        let mut answer = message_asset_from_rmf(&container, packet, self.build)?;
        if let Some(asset) = answer.as_mut() {
            asset.resource_bytes = Some(Arc::clone(&container));
        }
        if answer.is_some() {
            self.packet_hits += 1;
        } else {
            self.packet_misses += 1;
        }
        Ok(answer)
    }

    fn character_action_message_asset(
        &mut self,
        character: (u16, u16),
        action: u16,
        packet: u16,
    ) -> io::Result<Option<lycoris_engine::message::MessageAsset>> {
        let Some(container) = self.character_action_message_container(character.0, action)? else {
            self.packet_misses += 1;
            return Ok(None);
        };
        let mut answer = message_asset_from_rmf(&container, packet, self.build)?;
        if let Some(asset) = answer.as_mut() {
            asset.resource_bytes = Some(Arc::clone(&container));
        }
        if answer.is_some() {
            self.packet_hits += 1;
        } else {
            self.packet_misses += 1;
        }
        Ok(answer)
    }

    fn character_action_message_bytes(
        &mut self,
        character: (u16, u16),
        action: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.character_action_message_container(character.0, action)
    }

    fn person_form_name(&self, form: u32) -> Option<[u8; 32]> {
        self.source.person_form_name(form)
    }

    fn glyph_metrics(&mut self) -> io::Result<lycoris_engine::message::FontMetrics> {
        Ok(self.basic_font())
    }

    fn prepare_script_resource_metadata(&mut self) -> io::Result<()> {
        if self.datacenter.is_none() {
            self.datacenter = Some(lycoris_formats::datacenter::DataCenter::load(
                self.source.as_ref(),
                DECODE_LIMIT,
            )?);
        }
        if self.message_index_metadata.is_none() {
            self.message_index_metadata = Some(item_window::MessageIndexMetadata::load(
                self.source.as_ref(),
            )?);
        }
        Ok(())
    }

    fn character_file_source_owned(&self) -> bool {
        true
    }

    fn prepared_character_file_alias(
        &mut self,
        character: u16,
        kind: u8,
        list: u16,
    ) -> io::Result<Option<u16>> {
        // The datacenter is build-independent: USA, Japan and mods share it.
        self.datacenter
            .as_mut()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "character-file aliases were not prepared",
                )
            })?
            .file_alias(u32::from(character), kind, list)
    }

    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        list: u16,
    ) -> io::Result<Option<lycoris_engine::character_files::SourceSpan>> {
        let Some(file) =
            lycoris_engine::placement::character_file(u32::from(character), self.build)
        else {
            return Ok(None);
        };
        let disk = file.disk;
        let size = match self.source.size(disk) {
            Ok(size) => size,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let centre = self.datacenter.as_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "character-file index was not prepared",
            )
        })?;

        Ok(centre
            .regions_of_disk(disk, size)?
            .into_iter()
            .find(|region| region.kind == usize::from(kind))
            .and_then(|region| {
                region
                    .entries
                    .into_iter()
                    .find(|entry| entry.slot == usize::from(list) && entry.bytes != 0)
            })
            .map(|entry| lycoris_engine::character_files::SourceSpan {
                disk: disk.0,
                offset: entry.offset,
                length: entry.bytes,
            }))
    }

    fn prepare_character_file(
        &mut self,
        span: lycoris_engine::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        if span.length > DECODE_LIMIT as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "character file exceeds decode limit",
            ));
        }
        self.source
            .read_range(DiskIndex(span.disk), span.offset, span.length)
            .map(|bytes| Some(Arc::from(bytes)))
    }

    fn fixed_message_source_owned(&self) -> bool {
        true
    }

    fn fixed_message_span(
        &mut self,
        data: u16,
    ) -> io::Result<Option<lycoris_engine::world::talk_resources::SourceSpan>> {
        let metadata = self.message_index_metadata.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "fixed-message index was not prepared",
            )
        })?;
        metadata.span(data)
    }

    fn prepare_fixed_message_data(&mut self, data: u16) -> io::Result<Option<Arc<[u8]>>> {
        let metadata = self.message_index_metadata.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "fixed-message index was not prepared",
            )
        })?;
        if metadata.span(data)?.is_none() {
            return Ok(None);
        }
        let bytes = item_window::read_message_data(self.source.as_ref(), data)?;
        Ok(Some(Arc::from(bytes)))
    }

    fn fixed_message_asset_from_bytes(
        &mut self,
        bytes: &[u8],
        packet: u16,
    ) -> io::Result<Option<lycoris_engine::message::MessageAsset>> {
        message_asset_from_rmf(bytes, packet, self.build)
    }

    fn fixed_message_asset(
        &mut self,
        data: u16,
        packet: u16,
    ) -> io::Result<Option<lycoris_engine::message::MessageAsset>> {
        let container = item_window::read_message_data(self.source.as_ref(), data)?;
        message_asset_from_rmf(&container, packet, self.build)
    }

    fn animation_script(&mut self, address: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
        let key = (address.disk.0, address.set, address.index);
        if let Some(cached) = self.animation_scripts.get(&key) {
            return Ok(cached.clone());
        }
        let text = format!(
            "{}#{}.{}/{}",
            address.disk.0,
            address.kind(),
            address.entry(),
            address.member() + 1
        );
        let parsed = text.parse::<vfs::Address>().map_err(io::Error::other)?;
        let mut reader = vfs::Vfs::new(self.source.as_ref(), DECODE_LIMIT);
        let script = match Self::read_character_vfs(&self.packing_files, &mut reader, &parsed) {
            Ok(bytes) if bytes.len() >= 12 => Some(Arc::from(bytes)),
            Ok(_) => None,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                ) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        self.animation_scripts.insert(key, script.clone());
        Ok(script)
    }

    fn animation_set_source(&mut self, disk: DiskIndex, set: u32) -> io::Result<Option<Arc<[u8]>>> {
        let text = format!("{}#{}.{}", disk.0, set >> 10, set & 0x3ff);
        let address = text.parse::<vfs::Address>().map_err(io::Error::other)?;
        let mut reader = vfs::Vfs::new(self.source.as_ref(), DECODE_LIMIT);
        match Self::read_character_vfs_keyed(&self.packing_files, &mut reader, &address) {
            Ok((bytes, member)) => {
                // Validate the full declared table before handing it to an owner.
                // Keep all original bytes, holes and aliases; no FAS filtering.
                let table = lycoris_formats::kods::Kods::parse(&bytes, 0)?;
                for index in (0..table.count).step_by(2) {
                    table.internal_address(index)?;
                }
                let bytes: Arc<[u8]> = Arc::from(bytes);
                // A member with no key of its own (not read from this disc)
                // leaves the source to be stored.
                if let Some(member) = member.map_or(Some(None), |key| key.map(Some)) {
                    lycoris_core::snapshot::disc::note(
                        &bytes,
                        lycoris_core::snapshot::disc::DiscKey::Vfs {
                            address: text,
                            member: member.map(Box::new),
                        },
                    );
                }
                Ok(Some(bytes))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn retained_clip_facts(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
        frame: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        self.with_retained_clip(address, source, |provider| {
            provider.clip_facts_at(address, frame, had)
        })
    }

    fn sample_retained_pose(
        &mut self,
        request: PoseRequest<'_>,
        source: Arc<[u8]>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.with_retained_clip(request.clip, source, |provider| {
            provider.sample_pose(request, pose)
        })
    }

    fn retained_animation_binding_tracks(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Vec<lycoris_engine::animation_colour::ColourControllerTrack>>> {
        self.with_retained_clip(address, source, |provider| {
            provider.animation_binding_tracks(address)
        })
    }

    fn retained_animation_controller_flags(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        self.with_retained_clip(address, source, |provider| {
            provider.animation_controller_flags(address)
        })
    }

    fn retained_animation_signal(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
        name: &[u8],
        frame: f32,
    ) -> io::Result<Option<f32>> {
        self.with_retained_clip(address, source, |provider| {
            provider.animation_signal(address, name, frame)
        })
    }

    fn retained_animation_script(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        // ScriptSlot retains its own member Arc once installed. No global
        // address cache: reusing that cache could silently select a new source.
        Ok(kods_member_slice(&source, address.member() + 1)?
            .filter(|bytes| bytes.len() >= 12)
            .map(Arc::from))
    }

    fn animation_set_present(&mut self, disk: DiskIndex, set: u32) -> io::Result<Option<bool>> {
        let size = self.source.size(disk)?;
        let mut reader = match self.datacenter.take() {
            Some(center) => vfs::Vfs::with_center(self.source.as_ref(), DECODE_LIMIT, center),
            None => vfs::Vfs::new(self.source.as_ref(), DECODE_LIMIT),
        };
        let answer = reader
            .center()
            .and_then(|center| center.regions_of_disk(disk, size))
            .map(|regions| {
                regions.iter().any(|region| {
                    region.kind == (set >> 10) as usize
                        && region
                            .entries
                            .iter()
                            .any(|entry| entry.slot == (set & 0x3ff) as usize && entry.bytes != 0)
                })
            });
        self.datacenter = reader.into_center();
        answer.map(Some)
    }

    fn clip_facts_at(
        &mut self,
        address: ClipAddress,
        sample_frame: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        let Some(cache) = self.clip(address)? else {
            self.clip_misses += 1;
            return Ok(None);
        };
        let ClipCache {
            bytes,
            parsed,
            scratch,
            root_track,
            root_rotation_track,
            root_position_channel,
            root_position_type,
            root_rotation_type,
            duration,
            last_key_frame,
            tracks,
            ..
        } = cache;
        let fallback;
        let animation = if let Some(parsed) = parsed.as_ref() {
            Some(parsed.animation())
        } else {
            fallback = fas::parse(bytes, SEGMENT_LIMIT, Limits::default())?;
            fallback.as_ref()
        };
        let Some(animation) = animation else {
            self.clip_misses += 1;
            return Ok(None);
        };
        let mut root_velocity = [0.0f32; 3];
        if let Some(index) = *root_track
            && let Some(track) = animation.tracks.get(index)
            && let Some(channel) = root_position_channel.and_then(|index| track.channels.get(index))
        {
            let at = lycoris_assets::animation::try_sample_channel(channel, sample_frame, scratch);
            let next =
                lycoris_assets::animation::try_sample_channel(channel, sample_frame + 1.0, scratch);
            if let (
                Ok(lycoris_assets::animation::Sample::Vector(a)),
                Ok(lycoris_assets::animation::Sample::Vector(b)),
            ) = (at, next)
            {
                root_velocity = std::array::from_fn(|lane| b[lane] - a[lane]);
            }
        }
        let resolved = ResolvedClip {
            clip: ClipFacts {
                length: *duration,
                root_position_type: *root_position_type,
                root_rotation_type: *root_rotation_type,
                root_velocity,
                had_controller,
            },
            tracks: *tracks,
            root_track: *root_track,
            root_rotation_track: *root_rotation_track,
            last_key_frame: *last_key_frame,
        };
        self.clip_hits += 1;
        Ok(Some(resolved))
    }

    fn animation_controller_flags(&mut self, address: ClipAddress) -> io::Result<Option<[u8; 2]>> {
        let Some(cache) = self.clip(address)? else {
            return Ok(None);
        };
        if let Some(parsed) = cache.parsed.as_ref() {
            return Ok(Some(parsed.animation().flags));
        }
        Ok(fas::parse(&cache.bytes, SEGMENT_LIMIT, Limits::default())?
            .map(|animation| animation.flags))
    }

    fn animation_binding_tracks(
        &mut self,
        address: ClipAddress,
    ) -> io::Result<Option<Vec<lycoris_engine::animation_colour::ColourControllerTrack>>> {
        let Some(cache) = self.clip(address)? else {
            return Ok(None);
        };
        let fallback;
        let animation = if let Some(parsed) = cache.parsed.as_ref() {
            Some(parsed.animation())
        } else {
            fallback = fas::parse(&cache.bytes, SEGMENT_LIMIT, Limits::default())?;
            fallback.as_ref()
        };
        let Some(animation) = animation else {
            return Ok(None);
        };
        let mut tracks = Vec::with_capacity(animation.tracks.len());
        for track in &animation.tracks {
            let mut name = [0; 16];
            for (out, byte) in name.iter_mut().zip(track.name.iter()) {
                *out = *byte;
            }
            let selector = *cache.bytes.get(track.offset + 0x23).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "colour controller track byte 0x23 is outside the clip",
                )
            })?;
            tracks.push(lycoris_engine::animation_colour::ColourControllerTrack {
                name,
                name_hash: track.name_hash,
                lookup_name: selector < 0xf0,
                channels: track
                    .channels
                    .iter()
                    .map(
                        |channel| lycoris_engine::animation_colour::ControllerChannel {
                            type_id: channel.type_id,
                            selector: channel.slot,
                            axis: channel.axis,
                            per_object_flag: channel.per_object_flag,
                            parameter_kind: channel.parameter_kind,
                            key_count: channel.key_count,
                            parameter: channel.parameter.to_vec(),
                        },
                    )
                    .collect(),
            });
        }
        Ok(Some(tracks))
    }

    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        let entry_frames =
            self.link_entry_frames(request, pose.controller_nonnegative_applied())?;
        let blending = request.blend > 0.0 && request.snapshot.is_some();

        if let Some(engine_snapshot) = request.snapshot
            && let Some(cache) = self.clip(request.clip)?
        {
            cache.snapshot.prepare_in_place(engine_snapshot.len())?;
            if let Some(channels) = engine_snapshot.capture_bindings() {
                cache.binding.rebind_channels(channels)?;
            } else if engine_snapshot.is_node_keyed() {
                cache.binding.rebind_with(cache.names.len(), |track| {
                    cache
                        .names
                        .get(track)
                        .and_then(|name| engine_snapshot.node_named(name))
                })?;
            } else {
                cache.binding.rebind_identity(cache.tracks)?;
            }
            for node in 0..engine_snapshot.len() {
                let Some(point) = engine_snapshot.point(node) else {
                    continue;
                };
                let converted = lycoris_assets::complement::ComplementPoint {
                    position: point.position,
                    rotation: point.rotation,
                    scale: point.scale,
                };
                if point.stamped {
                    cache.snapshot.stamp(node, converted);
                } else {
                    cache.snapshot.seed(node, converted);
                }
            }
        }
        let (mut outcome, material_tracks, sampled_complement) = {
            let Some(cache) = self.clip(request.clip)? else {
                return Ok(None);
            };
            let ClipCache {
                bytes,
                parsed,
                pose: sampled,
                scratch,
                snapshot,
                binding,
                report,
                names,
                ..
            } = cache;
            let fallback;
            let animation = if let Some(parsed) = parsed.as_ref() {
                Some(parsed.animation())
            } else {
                fallback = fas::parse(bytes, SEGMENT_LIMIT, Limits::default())?;
                fallback.as_ref()
            };
            let Some(animation) = animation else {
                return Ok(None);
            };
            if let Some(engine_snapshot) = request.snapshot {
                if let Some(rows) = engine_snapshot.capture_stamps()
                    && (rows.len() != animation.tracks.len()
                        || rows
                            .iter()
                            .zip(&animation.tracks)
                            .any(|(row, track)| row.len() != track.channels.len()))
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "captured complement entries differ from source controller layout",
                    ));
                }
                snapshot.prepare_channel_stamps(animation)?;
                if let Some(rows) = engine_snapshot.capture_stamps() {
                    for (track, row) in rows.iter().enumerate() {
                        for (channel, stamp) in row.iter().enumerate() {
                            let Some(stamp) = stamp else { continue };
                            let value = match *stamp {
                                lycoris_engine::animation_driver::CapturedEntryStamp::Scalar(
                                    value,
                                ) => lycoris_assets::complement::EntryStamp::Scalar(value),
                                lycoris_engine::animation_driver::CapturedEntryStamp::Vector(
                                    value,
                                ) => lycoris_assets::complement::EntryStamp::Vector(value),
                            };
                            snapshot.set_channel_stamp(track, channel, value)?;
                        }
                    }
                }
            }

            let sampled_complement = blending;
            if let Some(entries) = request.root_only_entries {
                sample_root_only_into(
                    animation,
                    request.frame,
                    entries,
                    pose.controller_nonnegative_applied(),
                    sampled,
                    scratch,
                    entry_frames.as_deref(),
                )?;
            } else if request.second_controller {
                sample_second_controller_into(
                    animation,
                    request.frame,
                    request.include_script_only,
                    pose.controller_nonnegative_applied(),
                    sampled,
                    scratch,
                    entry_frames.as_deref(),
                )?;
            } else if sampled_complement {
                lycoris_assets::complement::sample_complement_into_with_controller_state(
                    animation,
                    request.frame,
                    request.blend,
                    snapshot,
                    binding,
                    lycoris_assets::complement::UnknownPolicy::Cut,
                    request.include_script_only,
                    sampled,
                    scratch,
                    report,
                    entry_frames.as_deref(),
                    pose.controller_nonnegative_applied(),
                )?;
            } else {
                sample_second_controller_into(
                    animation,
                    request.frame,
                    request.include_script_only,
                    pose.controller_nonnegative_applied(),
                    sampled,
                    scratch,
                    entry_frames.as_deref(),
                )?;
            }
            pose.prepare(animation.tracks.len())?;
            for (index, name) in names.iter().enumerate() {
                pose.set_name(index, name);
            }
            copy_pose(animation, sampled, pose)?;
            let material_tracks = actor_material_gap::sampled_tracks(animation, sampled);
            let outcome = PoseOutcome {
                unsupported_channel: unsupported_actor_pose_channel(animation, sampled, pose),
                tracks: animation.tracks.len(),
                refusals: sampled.refusals().len(),
                blended: if sampled_complement {
                    report.blended()
                } else {
                    0
                },
                unbound: if sampled_complement {
                    report.unbound()
                } else {
                    0
                },
                cuts: if sampled_complement {
                    report.cuts().len()
                } else {
                    0
                },
                confirmed_cuts: if sampled_complement {
                    report
                        .cuts()
                        .iter()
                        .filter(|cut| {
                            matches!(
                                cut.reason,
                                lycoris_assets::animation::Refusal::ComplementFloatStamp
                            )
                        })
                        .count()
                } else {
                    0
                },
            };
            (outcome, material_tracks, sampled_complement)
        };
        if actor_material_gap::has_candidates(&material_tracks)
            && outcome.unsupported_channel.is_none()
        {
            let active = self
                .model_material_index_for(request.clip.disk, request.model_selector)?
                .and_then(|index| index.active_gap(&material_tracks));
            if active.is_some() {
                let mut supported = std::collections::BTreeSet::new();
                if let (Some(tracks), Some(colour_layout), Some(texture_layout)) = (
                    self.animation_binding_tracks(request.clip)?,
                    self.actor_colour_layout(request.clip.disk, request.model_selector)?,
                    self.actor_texture_modifier_layout(request.clip.disk, request.model_selector)?,
                ) {
                    let mut model =
                        lycoris_engine::animation_colour::ModelColourState::new(colour_layout)?;
                    model.bind_tracks(&tracks, request.second_controller);
                    let mut texture =
                        lycoris_engine::animation_texture_modifier::TextureModifierRuntimeState
                            ::from_layout((*texture_layout).clone())?;
                    if texture
                        .bind_current(&model, request.second_controller)
                        .is_ok()
                    {
                        supported.extend(
                            texture
                                .bindings(request.second_controller)
                                .iter()
                                .filter(|binding| {
                                    // Texture-tag mode 2 writes these counters after
                                    // the World snapshot, from the draw camera.
                                    // Until that feedback is a deterministic
                                    // engine field, a SAF destination bound to
                                    // this exact record retains AC03.
                                    !binding
                                        .owner
                                        .scroll_record
                                        .is_some_and(|record| record.mode == 2)
                                })
                                .map(|binding| (binding.track, binding.channel)),
                        );
                    }
                }
                outcome.unsupported_channel = self
                    .model_material_index_for(request.clip.disk, request.model_selector)?
                    .and_then(|index| index.active_gap_except(&material_tracks, &supported));
            }
        }
        self.poses_sampled += 1;
        if sampled_complement {
            self.poses_blended += 1;
        }
        Ok(Some(outcome))
    }

    fn camera_rail_table(
        &mut self,
        map: Option<u32>,
    ) -> io::Result<Option<Arc<lycoris_engine::camera_rail::RailTable>>> {
        let Some(map) = map else {
            return Ok(None);
        };
        Ok(self.map_rails(map)?.map(|cache| cache.table.clone()))
    }

    fn camera_rail_sample(
        &mut self,
        map: Option<u32>,
        camera: usize,
        frame: f32,
    ) -> io::Result<Option<lycoris_engine::camera_runtime::PosePair>> {
        use lycoris_assets::animation::{Sample, try_sample_channel};
        let Some(map) = map else {
            return Ok(None);
        };
        let Some(cache) = self.map_rails(map)? else {
            return Ok(None);
        };
        let Some(pair) = cache.channels.get(camera).copied() else {
            return Ok(None);
        };
        let Some(facts) = cache.table.cameras.get(camera) else {
            return Ok(None);
        };
        let camera_rest = facts.camera_rest;
        let target_rest = facts.target_rest;
        let Some(owned) = cache.animation.as_ref() else {
            return Ok(Some(lycoris_engine::camera_runtime::PosePair {
                camera: camera_rest,
                target: target_rest,
            }));
        };
        let animation = owned.animation();
        let mut lane = |slot: Option<(usize, usize)>, rest: [f32; 3]| -> [f32; 3] {
            let Some((track, channel)) = slot else {
                return rest;
            };
            let Some(record) = animation
                .tracks
                .get(track)
                .and_then(|track| track.channels.get(channel))
            else {
                return rest;
            };
            match try_sample_channel(record, frame, &mut cache.scratch) {
                Ok(Sample::Vector(value)) => value,
                _ => rest,
            }
        };
        let camera_value = lane(pair.camera, camera_rest);
        let target_value = lane(pair.target, target_rest);
        Ok(Some(lycoris_engine::camera_runtime::PosePair {
            camera: camera_value,
            target: target_value,
        }))
    }

    fn prepared_background_environment(
        &mut self,
        map: u32,
    ) -> io::Result<Option<lycoris_engine::world::background_environment::PreparedEnvironment>>
    {
        Ok(self
            .map_phase_consumers
            .get(&map)
            .map(|prepared| prepared.environment()))
    }

    fn sample_background_ambient_quad(
        &mut self,
        map: u32,
        frame: f32,
    ) -> io::Result<Option<[u32; 4]>> {
        Ok(self
            .map_phase_consumers
            .get(&map)
            .and_then(|prepared| prepared.ambient_quad(frame)))
    }

    fn map_animation_attaches(&mut self, map: u32) -> io::Result<bool> {
        Ok(self
            .scene_cameras
            .get(&map)
            .is_none_or(|table| table.animation_attaches))
    }

    fn map_environment_colour(&mut self, map: u32) -> io::Result<Option<u32>> {
        self.scene_cameras
            .get(&map)
            .map(|table| table.environment_colour)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    format!("map {map} environment colour not prepared"),
                )
            })
    }

    fn prepared_background_rbad(
        &mut self,
        map: u32,
    ) -> io::Result<Option<lycoris_engine::world::background_global::PreparedRbad>> {
        Ok(self.map_rbad.get(&map).cloned())
    }
    fn admit_background_environment(
        &mut self,
        map: u32,
        phases: lycoris_engine::world::background_global::EnvironmentPhases,
        phase_changes: bool,
    ) -> io::Result<()> {
        let prepared = self.map_phase_consumers.get(&map).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} background phase controllers are unprepared"),
            )
        })?;
        prepared.validate(phases, phase_changes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!("map {map} background phase: {error}"),
            )
        })
    }
    fn sample_map_fog_colour_at_frame(
        &mut self,
        map: u32,
        frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        self.sample_map_fog_colour_at_optional_frame(map, Some(frame))
    }
    fn sample_map_fog_colour_at_optional_frame(
        &mut self,
        map: u32,
        frame: Option<f32>,
    ) -> io::Result<Option<[f32; 3]>> {
        let prepared = self.map_fog_colours.get(&map).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} FogColor is unprepared"),
            )
        })?;
        prepared
            .as_ref()
            .map(|channel| {
                let frame = frame.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "RBAD GetPlayingAnimationFrame(0) owner is unavailable for FogColor",
                    )
                })?;
                channel.sample_at_frame(frame)
            })
            .transpose()
    }

    fn sample_map_fog_colour(&mut self, map: u32, day_ticks: u32) -> io::Result<Option<[f32; 3]>> {
        let prepared = self.map_fog_colours.get(&map).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} FogColor channel not prepared"),
            )
        })?;
        prepared
            .as_ref()
            .map(|channel| channel.sample(day_ticks))
            .transpose()
    }

    fn camera_scene_object(
        &mut self,
        map: Option<u32>,
        selector: u8,
        cut: u32,
        target: bool,
        frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        let Some(map) = map else { return Ok(None) };
        let Some(name) = lycoris_assets::camera::requested_camera_name(u32::from(selector), cut)
        else {
            return Ok(None);
        };
        let table = self.scene_camera_table(map)?;
        let sampled =
            Self::decode_scene_cameras(&table.scene, table.animation.as_deref(), true, frame)?;
        if target {
            let mut target_name = [0; CAMERA_NAME_BYTES];
            target_name[..name.len()].copy_from_slice(&name);
            target_name[name.len()..name.len() + 6].copy_from_slice(b"Target");
            Ok(sampled
                .iter()
                .find(|entry| entry.target_name == Some(target_name))
                .and_then(|entry| entry.target_position))
        } else {
            Ok(sampled
                .iter()
                .find(|entry| scene_camera_name_equals(&entry.name, &name))
                .and_then(|entry| entry.position))
        }
    }

    fn camera_scene_lens(
        &mut self,
        map: Option<u32>,
        selector: u8,
        cut: u32,
    ) -> io::Result<Option<lycoris_engine::camera_runtime::AuthoredLens>> {
        let Some(map) = map else {
            return Ok(None);
        };
        let Some(name) = lycoris_assets::camera::requested_camera_name(u32::from(selector), cut)
        else {
            return Ok(None);
        };
        let table = self.scene_camera_table(map)?;
        let found = table
            .entries
            .iter()
            .find(|entry| scene_camera_name_equals(&entry.name, &name))
            .map(|entry| entry.lens);
        if found.is_some() {
            self.camera_lens_hits += 1;
        }
        Ok(found)
    }

    fn camera_scene_local_object(
        &mut self,
        map: Option<u32>,
        selector: u8,
        cut: u32,
        target: bool,
        frame: f32,
    ) -> io::Result<Option<lycoris_engine::camera_runtime::SceneObject>> {
        let Some(map) = map else { return Ok(None) };
        let Some(name) = lycoris_assets::camera::requested_camera_name(u32::from(selector), cut)
        else {
            return Ok(None);
        };
        let table = self.scene_cameras.get(&map).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "camera local object needs a prepared scene table",
            )
        })?;
        let sampled =
            Self::decode_scene_cameras(&table.scene, table.animation.as_deref(), true, frame)?;
        if target {
            let mut target_name = [0; CAMERA_NAME_BYTES];
            target_name[..name.len()].copy_from_slice(&name);
            target_name[name.len()..name.len() + 6].copy_from_slice(b"Target");
            Ok(sampled
                .iter()
                .find(|entry| entry.target_name == Some(target_name))
                .and_then(|entry| entry.target_local_object))
        } else {
            Ok(sampled
                .iter()
                .find(|entry| scene_camera_name_equals(&entry.name, &name))
                .and_then(|entry| entry.local_object))
        }
    }

    fn camera_scene_names(
        &mut self,
        map: u32,
        name: lycoris_engine::world::camera::SceneCameraName,
    ) -> io::Result<Option<bool>> {
        if name.cut == 0 {
            return Ok(None);
        }
        let table = self.scene_camera_table(map)?;
        Self::scene_camera_names(&table, name)
    }

    fn has_landscape(&mut self, map: u32) -> bool {
        matches!(self.landscape(map), Ok(Some(_)))
    }

    fn select_field_landscape(
        &mut self,
        resource: lycoris_engine::world::MapResource,
        runtime: Option<&lycoris_engine::world::field_landscape::Runtime>,
    ) -> io::Result<()> {
        let cache = self.landscapes.get_mut(&resource.map).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "terrain selection requires a prepared map",
            )
        })?;
        let Some(cache) = cache else {
            return Ok(());
        };
        if cache.runtime_owner == Some(resource) && runtime.is_none() {
            return Ok(());
        }
        if let Some(saved) = runtime {
            saved.validate_bounds()?;
            if let Some(source) = saved.ground_source {
                let current = self
                    .map_ground
                    .get(&resource.map)
                    .copied()
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            "restored terrain content metadata is unprepared",
                        )
                    })?
                    .identity(resource)?;
                if source != current {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "restored terrain content differs from prepared source",
                    ));
                }
            }
            if saved.resource != resource || saved.groups.len() != cache.states.len() {
                return Err(io::Error::other(
                    "restored terrain resource/group identity mismatch",
                ));
            }
            match &cache.field_binding {
                Some(Ok(binding)) => binding.validate_runtime(saved)?,
                _ if saved.binding => {
                    return Err(io::Error::other("restored terrain binding is unavailable"));
                }
                _ => {}
            }
        }
        cache.reset_runtime();
        if let Some(saved) = runtime {
            for (state, group) in cache.states.iter_mut().zip(&saved.groups) {
                state.flags = group.flags;
                state.origin = group.origin;
            }
            if let Some(Ok(binding)) = &mut cache.field_binding {
                binding.restore_runtime(saved);
            }
        }
        cache.runtime_owner = Some(resource);
        Ok(())
    }

    fn capture_field_landscape(
        &mut self,
        out: &mut lycoris_engine::world::field_landscape::Runtime,
    ) -> io::Result<bool> {
        let Some(cache) = self
            .landscapes
            .get(&out.resource.map)
            .and_then(Option::as_ref)
        else {
            return Ok(false);
        };
        if cache.runtime_owner != Some(out.resource) {
            return Err(io::Error::other(
                "terrain capture has no selected native owner",
            ));
        }
        let source = self
            .map_ground
            .get(&out.resource.map)
            .copied()
            .map(|metadata| metadata.identity(out.resource))
            .transpose()?;
        out.ground_source = source;
        out.groups.clear();
        out.groups.extend(cache.states.iter().map(|state| {
            lycoris_engine::world::field_landscape::Group {
                flags: state.flags,
                origin: state.origin,
            }
        }));
        out.binding = false;
        out.grids.clear();
        out.locals.clear();
        out.euler = [0.0; 3];
        if let Some(Ok(binding)) = &cache.field_binding {
            binding.capture_runtime(out);
        }
        out.validate_bounds()?;
        Ok(true)
    }

    fn update_field_landscape(
        &mut self,
        map: u32,
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        view: lycoris_engine::background::ObjectVisibilityView<'_>,
    ) -> io::Result<()> {
        let cached = self.landscapes.get_mut(&map).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} field landscape not prepared"),
            )
        })?;
        let Some(cache) = cached.as_mut() else {
            return Ok(());
        };
        if !cache.field_prepared {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} field landscape scene binding not prepared"),
            ));
        }
        match &mut cache.field_binding {
            // An attached group is hidden without replacing its previous
            // origin. Visible queries clear the bit and publish the current
            // matrix.
            Some(Ok(binding)) => {
                binding.update_query_targets(&mut cache.states, frame, day, objects, map, view)?;
            }
            Some(Err(error)) => {
                return Err(io::Error::new(io::ErrorKind::Unsupported, error.clone()));
            }
            // With no scene binding no group attached an object: each takes
            // its authored words and its group writes.
            None => {
                let landscape = rlf::parse(&cache.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
                if cache.states.len() != landscape.groups.len()
                    || cache.authored.len() != landscape.groups.len()
                {
                    return Err(io::Error::other("field terrain group count mismatch"));
                }
                let first = field_landscape::first_headers(&landscape.groups);
                for (index, group) in landscape.groups.iter().enumerate() {
                    field_landscape::apply_group_writes(
                        &mut cache.states[index],
                        cache.authored[index],
                        group.id,
                        first[index],
                        view.landscape,
                    );
                }
            }
        }
        cache.selectable.sync(&cache.authored, view.landscape);
        Ok(())
    }

    fn landscape_enable_groups(&mut self, map: u32) -> io::Result<Option<u8>> {
        let Some(prepared) = self.landscapes.get(&map) else {
            return Ok(None); // map preparation has not resolved this owner
        };
        let present = prepared
            .as_ref()
            .map_or(0, |cache| cache.selectable.present());
        Ok(Some(present))
    }

    fn apply_landscape_enable(
        &mut self,
        resource: lycoris_engine::world::MapResource,
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        view: lycoris_engine::background::ObjectVisibilityView<'_>,
    ) -> io::Result<Option<bool>> {
        let Some(cache) = self
            .landscapes
            .get_mut(&resource.map)
            .and_then(Option::as_mut)
            .filter(|cache| cache.runtime_owner == Some(resource))
        else {
            return Ok(None);
        };
        let mut changed = false;
        let mut refresh = false;
        for (index, header) in (0u8..).zip(cache.selectable.headers) {
            let Some(header) = header else {
                continue;
            };
            let Some(&authored) = cache.authored.get(header) else {
                return Err(io::Error::other(
                    "selectable landscape group is unavailable",
                ));
            };
            let desired = SelectableGroups::desired(index, authored, view.landscape);
            if cache.selectable.applied[usize::from(index)] == Some(desired) {
                continue;
            }
            // An attached group's bit follows its object at every query: the
            // binding's refresh decides it.
            if matches!(&cache.field_binding, Some(Ok(binding)) if binding.attaches(header)) {
                refresh = true;
                continue;
            }
            let Some(state) = cache.states.get_mut(header) else {
                return Err(io::Error::other(
                    "selectable landscape group is unavailable",
                ));
            };
            let flags = if desired {
                state.flags | 0x8000
            } else {
                state.flags & 0x7fff
            };
            changed |= flags != state.flags;
            state.flags = flags;
            cache.selectable.applied[usize::from(index)] = Some(desired);
        }
        if refresh && let Some(Ok(binding)) = &mut cache.field_binding {
            let previous = cache.states.clone();
            binding.update_query_targets(
                &mut cache.states,
                frame,
                day,
                objects,
                resource.map,
                view,
            )?;
            for (after, before) in cache.states.iter().zip(&previous) {
                changed |= after.flags != before.flags
                    || after.origin.map(f32::to_bits) != before.origin.map(f32::to_bits);
            }
            cache.selectable.sync(&cache.authored, view.landscape);
        }
        Ok(Some(changed))
    }

    fn ground_effect_height(
        &mut self,
        map: Option<u32>,
        point: [f32; 3],
        max_distance: f32,
    ) -> io::Result<Option<f32>> {
        let Some(map) = map else {
            return Ok(None);
        };
        let Some(cache) = self.landscape(map)? else {
            return Ok(None);
        };
        if !cache.field_prepared {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} DNAL scene binding not prepared"),
            ));
        }
        match &cache.field_binding {
            Some(Ok(binding)) => binding.height(point, max_distance),
            Some(Err(error)) => Err(io::Error::new(io::ErrorKind::Unsupported, error.clone())),
            None => Ok(None),
        }
    }

    fn ground_height(
        &mut self,
        map: Option<u32>,
        point: [f32; 3],
    ) -> io::Result<Option<GroundHit>> {
        let Some(map) = map else {
            self.ground_misses += 1;
            return Ok(None);
        };
        let Some(cache) = self.landscape(map)? else {
            self.ground_misses += 1;
            return Ok(None);
        };
        let LandscapeCache { bytes, states, .. } = cache;
        let landscape = rlf::parse(bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        let result = lycoris_assets::landscape::query_background(
            Some(&landscape),
            states,
            lycoris_assets::landscape::BackgroundQuery {
                point,

                top_parent_y: None,
                enabled: true,
                max_triangles_per_group: LANDSCAPE_QUERY_TRIANGLES,
            },
            |_, _| Ok(()),
        )?;
        let Some(selection) = result.cache_update else {
            self.ground_misses += 1;
            return Ok(None);
        };
        self.ground_hits += 1;
        Ok(Some(GroundHit {
            height: result.height,
            // A set hit flag means a normal hit was accepted.
            accepted: selection.hit_flags & 1 != 0,
            payload: selection.normal_payload,
            group: (selection.normal_payload >> 24) as u8,

            land_event: selection.event_payload,
            // The nearest accepted kind-2 camera triangle.
            camera_payload: selection.camera_payload,
        }))
    }

    fn prepare_native_fall_ground(
        &mut self,
        binding: lycoris_engine::world::fall_ground::GroundBinding,
        runtime: Option<&lycoris_engine::world::field_landscape::Runtime>,
        frame: &lycoris_engine::world::fall_ground::GroundFrame,
    ) -> io::Result<Box<dyn lycoris_engine::world::fall_ground::PreparedGroundSource>> {
        fall_ground::snapshot(self, binding, runtime, frame)
    }

    fn prepared_ground_admission(
        &mut self,
        binding: lycoris_engine::world::fall_ground::GroundBinding,
    ) -> io::Result<lycoris_engine::world::fall_ground::GroundAdmission> {
        fall_ground::admission(self, binding)
    }

    fn native_ground_height(
        &mut self,
        map: Option<u32>,
        point: [f32; 3],
    ) -> io::Result<Option<lycoris_engine::world::fall_ground::NativeHeight>> {
        fall_ground::collision_height(self, map, point)
    }

    fn prepared_ground_identity(
        &mut self,
        binding: lycoris_engine::world::fall_ground::GroundBinding,
    ) -> io::Result<Option<lycoris_engine::world::fall_ground::GroundSourceIdentity>> {
        fall_ground::admission(self, binding)?;
        binding
            .resource
            .and_then(|resource| {
                self.map_ground
                    .get(&resource.map)
                    .map(|metadata| metadata.identity(resource))
            })
            .transpose()
    }

    fn orbit_camera_cross_line(
        &mut self,
        map: Option<u32>,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<[f32; 3]>> {
        let Some(map) = map else {
            return Ok(None);
        };
        let Some(cache) = self.landscape(map)? else {
            return Ok(None);
        };
        let LandscapeCache { bytes, states, .. } = cache;
        let landscape = rlf::parse(bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        let Some(index) = landscape
            .groups
            .iter()
            .position(|g| g.flags & 3 == 2 && g.id == 10)
        else {
            return Ok(None);
        };
        Ok(lycoris_assets::landscape::search_cross_line_mode(
            &landscape.groups[index],
            landscape.vertices,
            states[index],
            from,
            to,
            LANDSCAPE_EDGES,
            true,
        )?
        .map(|hit| hit.cross))
    }

    fn kick_cross_line(
        &mut self,
        map: Option<u32>,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        let Some(map) = map else { return Ok(None) };
        let Some(cache) = self.landscape(map)? else {
            return Ok(None);
        };
        let LandscapeCache { bytes, states, .. } = cache;
        let landscape = rlf::parse(bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        let index = usize::from(group);
        let (Some(record), Some(state)) = (landscape.groups.get(index), states.get(index).copied())
        else {
            return Ok(None);
        };
        Ok(lycoris_assets::landscape::search_cross_line_mode(
            record,
            landscape.vertices,
            state,
            from,
            to,
            LANDSCAPE_EDGES,
            true,
        )?
        .map(|hit| CrossSegment {
            a: hit.a,
            b: hit.b,
            cross: hit.cross,
        }))
    }

    fn landscape_group_id(&mut self, map: u32, group: u8) -> io::Result<Option<u8>> {
        let Some(cache) = self.landscape(map)? else {
            return Ok(None);
        };
        let landscape = rlf::parse(&cache.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        Ok(landscape
            .groups
            .get(usize::from(group))
            .map(|record| record.id))
    }

    fn ground_cross_line(
        &mut self,
        map: Option<u32>,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        let Some(map) = map else {
            self.cross_misses += 1;
            return Ok(None);
        };
        let Some(cache) = self.landscape(map)? else {
            self.cross_misses += 1;
            return Ok(None);
        };
        let LandscapeCache { bytes, states, .. } = cache;
        let landscape = rlf::parse(bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
        let index = usize::from(group);
        let (Some(record), Some(state)) = (landscape.groups.get(index), states.get(index).copied())
        else {
            self.cross_misses += 1;
            return Ok(None);
        };
        let found = lycoris_assets::landscape::search_cross_line(
            record,
            landscape.vertices,
            state,
            from,
            to,
            LANDSCAPE_EDGES,
        )?;
        match found {
            Some(segment) => {
                self.cross_hits += 1;
                Ok(Some(CrossSegment {
                    a: segment.a,
                    b: segment.b,
                    cross: segment.cross,
                }))
            }
            None => {
                self.cross_misses += 1;
                Ok(None)
            }
        }
    }

    fn dynamics_rig(&mut self, actor: ActorId, disk: DiskIndex) -> io::Result<Option<DynamicsRig>> {
        self.dynamics_rig_for(actor, disk, None)
    }

    /// [`EventAssets::dynamics_rig`] for one model: the `NDNC` managers of the
    /// chain the selector's own kind-0 entry addresses. A model change is a
    /// different rig, not a cache miss on the same one.
    fn dynamics_rig_for(
        &mut self,
        actor: ActorId,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<DynamicsRig>> {
        let _ = actor;
        let Some(package) = self.model_chain_for(disk, selector)? else {
            self.rig_misses += 1;
            return Ok(None);
        };
        let Ok(segments) = chain::segments(package, SEGMENT_LIMIT) else {
            self.rig_misses += 1;
            return Ok(None);
        };
        let Some(tree_segment) = segments.iter().find(|segment| segment.magic == *b"FSS\0") else {
            self.rig_misses += 1;
            return Ok(None);
        };
        let Ok(tree) = ssf::parse(tree_segment, NODE_LIMIT, NODE_LIMIT) else {
            self.rig_misses += 1;
            return Ok(None);
        };

        let mut rig = match lycoris_engine::dynamics::rig_from_tree(
            &tree,
            &segments,
            lycoris_engine::dynamics::IDENTITY,
            None,
            lycoris_engine::dynamics::tables::Limits::default(),
        ) {
            Ok(rig) => rig,
            Err(_) => {
                self.rig_misses += 1;
                return Ok(None);
            }
        };
        if rig.active_managers() == 0 {
            self.rig_misses += 1;
            return Ok(None);
        }

        rig.defer_initialization_until_first_input();
        let mut node_names = Vec::new();
        node_names
            .try_reserve_exact(tree.nodes.len())
            .map_err(io::Error::other)?;
        for node in &tree.nodes {
            let mut name = [0u8; TRACK_NAME_BYTES];
            if let Some(source) = node.name {
                for (slot, byte) in name.iter_mut().zip(source.iter().take(TRACK_NAME_BYTES)) {
                    *slot = *byte;
                }
            }
            node_names.push(name);
        }
        self.rig_hits += 1;
        self.rig_managers += rig.active_managers() as u64;
        Ok(Some(DynamicsRig::new(rig, node_names)))
    }

    fn map_particle_pack(
        &mut self,
        map: u32,
    ) -> io::Result<Option<Arc<lycoris_engine::world::MapParticlePack>>> {
        if let Some(pack) = self.map_particles.get(&map) {
            return Ok(pack.clone());
        }
        let pack = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            self.source.as_ref(),
            map,
            DEFAULT_READ_LIMIT as usize,
        )?
        .as_ref()
        .map(Self::decode_map_particles)
        .transpose()?
        .flatten();
        self.cache_map_particles(map, pack.clone());
        Ok(pack)
    }

    fn sample_map_particles(
        &mut self,
        pack: &lycoris_engine::world::MapParticlePack,
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        euler: &mut [f32; 3],
    ) -> io::Result<Vec<lycoris_engine::world::map_particles::ParticleFrame>> {
        map_particles::sample(
            &mut self.map_particle_sampler,
            pack,
            frame,
            day,
            objects,
            locals,
            euler,
        )
    }

    fn sample_map_particles_with_root(
        &mut self,
        pack: &lycoris_engine::world::MapParticlePack,
        frame: Option<f32>,
        day: f32,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        euler: &mut [f32; 3],
        root: Option<lycoris_engine::world::background_vibration::RootPosition>,
    ) -> io::Result<Vec<lycoris_engine::world::map_particles::ParticleFrame>> {
        map_particles::sample_with_position(
            &mut self.map_particle_sampler,
            pack,
            frame,
            day,
            objects,
            locals,
            euler,
            root.map(|root| (root.node, root.position)),
        )
    }

    fn sample_map_particles_with_camera(
        &mut self,
        pack: &lycoris_engine::world::MapParticlePack,
        frame: Option<f32>,
        day: Option<f32>,
        objects: &[lycoris_engine::world::map_object_animation::Frame],
        locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        euler: &mut [f32; 3],
        root: Option<lycoris_engine::world::background_vibration::RootPosition>,
        camera: Option<lycoris_engine::particles::frame::CameraFrame>,
        active: &[bool],
    ) -> io::Result<Vec<lycoris_engine::world::map_particles::ParticleFrame>> {
        map_particles::sample_with_camera(
            &mut self.map_particle_sampler,
            pack,
            frame,
            day,
            objects,
            locals,
            euler,
            root.map(|root| (root.node, root.position)),
            camera,
            active,
        )
    }

    fn actor_particle_pack(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::world::MapParticlePack>>> {
        let key: actor_particles::ActorPackKey = (disk.0, selector);
        if let Some(pack) = self.actor_particles.get(&key) {
            return Ok(pack.clone());
        }
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            actor_particles::cache(&mut self.actor_particles, key, None);
            return Ok(None);
        };
        let package = bytes.to_vec();
        let chain = self.model_chain_key(disk, selector);
        let address = actor_particles::address(disk, selector);
        // A typed `MapParticleRefusal` names an engine branch with no runtime
        // owner and is the world's to apply its policy to; every other error
        // is malformed source and propagates. Neither is cached as an absent
        // answer, so a policy change re-decodes rather than seeing "no tree".
        let pack = map_particles::decode(disk.0, address, package)?;
        if let (Some(pack), Some(chain)) = (&pack, chain) {
            lycoris_core::snapshot::disc::note(&pack.package, chain);
        }
        actor_particles::cache(&mut self.actor_particles, key, pack.clone());
        Ok(pack)
    }

    fn actor_node_tree(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::particles::tree::Hierarchy>>> {
        let key: actor_particles::ActorPackKey = (disk.0, selector);
        if let Some(tree) = self.actor_node_trees.get(&key) {
            return Ok(tree.clone());
        }
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            self.actor_node_trees.insert(key, None);
            return Ok(None);
        };
        let hierarchy = lycoris_engine::particles::tree::hierarchy(bytes)?;
        let answer = (!hierarchy.0.is_empty()).then(|| Arc::new(hierarchy));
        self.actor_node_trees.insert(key, answer.clone());
        Ok(answer)
    }

    fn actor_dynamics_world(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::dynamics::tables::WorldNodes>>> {
        let key: ModelKey = (disk.0, selector);
        if let Some(answer) = self.actor_dynamics_worlds.get(&key) {
            return Ok(answer.clone());
        }
        let package = self.model_chain_for(disk, selector)?;
        let answer = package
            .and_then(background_nodes::package_world_nodes)
            .map(Arc::new);
        self.actor_dynamics_worlds.insert(key, answer.clone());
        Ok(answer)
    }

    fn actor_texture_database_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::tail_effects::TextureDatabaseLayout>>> {
        let key = (disk.0, selector);
        if let Some(layout) = self.tail_texture_layouts.get(&key) {
            return Ok(layout.clone());
        }
        let bytes: Option<Arc<[u8]>> = self.model_chain_for(disk, selector)?.map(Arc::from);
        if let (Some(bytes), Some(chain)) = (&bytes, self.model_chain_key(disk, selector)) {
            lycoris_core::snapshot::disc::note(bytes, chain);
        }
        let layout = bytes
            .map(lycoris_engine::tail_effects::TextureDatabaseLayout::from_package)
            .transpose()?
            .map(Arc::new);
        self.tail_texture_layouts.insert(key, layout.clone());
        Ok(layout)
    }

    fn map_scene_package(&mut self, map: u32) -> io::Result<Option<Arc<Vec<u8>>>> {
        if let Some(package) = self.map_scene_packages.get(&map) {
            return Ok(package.clone());
        }
        let package = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            self.source.as_ref(),
            map,
            DEFAULT_READ_LIMIT as usize,
        )?
        .as_ref()
        .map(|archive| archive.decode_attachment(3, 32 * 1024 * 1024))
        .transpose()?
        .flatten()
        .map(Arc::new);
        // A handful of maps is ever attached; keep the cache small.
        if self.map_scene_packages.len() >= 8 {
            self.map_scene_packages.clear();
        }
        self.map_scene_packages.insert(map, package.clone());
        Ok(package)
    }

    fn depth_model(
        &mut self,
        source: lycoris_engine::world::auto_focus::depth::DepthSource,
    ) -> io::Result<Option<Arc<lycoris_engine::world::auto_focus::depth::DepthModel>>> {
        use lycoris_engine::world::auto_focus::depth::{DepthModel, DepthSource};
        if let Some(model) = self.depth_models.get(&source) {
            return Ok(model.clone());
        }
        let decoded = match source {
            DepthSource::Map(map) => match self.map_scene_package(map)? {
                Some(package) => Some(DepthModel::from_package(&package)),
                None => None,
            },
            DepthSource::Actor { disk, selector } => {
                match self.model_chain_for(DiskIndex(disk), selector)? {
                    Some(bytes) => Some(DepthModel::from_package(bytes)),
                    None => None,
                }
            }
        };
        // A few maps and the drawn characters' models; keep the cache small.
        if self.depth_models.len() >= 64 {
            self.depth_models.clear();
        }
        match decoded {
            Some(Ok(model)) => {
                let model = Some(Arc::new(model));
                self.depth_models.insert(source, model.clone());
                Ok(model)
            }
            // A package the decoder refuses is asked once; it stays out.
            Some(Err(error)) => {
                self.depth_models.insert(source, None);
                Err(error)
            }
            None => {
                self.depth_models.insert(source, None);
                Ok(None)
            }
        }
    }

    fn actor_clip_out_model(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::clip_out_model::ClipOutModel>>> {
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            return Ok(None);
        };
        let model = lycoris_engine::clip_out_model::ClipOutModel::from_package(bytes)?;
        Ok(Some(Arc::new(model)))
    }

    fn actor_colour_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::animation_colour::ColourModelLayout>>> {
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            return Ok(None);
        };
        let layout = lycoris_engine::animation_colour::ColourModelLayout::from_package(bytes)?;
        Ok(Some(Arc::new(layout)))
    }

    fn actor_texture_modifier_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::animation_texture_modifier::TextureModifierLayout>>>
    {
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            return Ok(None);
        };
        let layout =
            lycoris_engine::animation_texture_modifier::TextureModifierLayout::from_package(bytes)?;
        Ok(Some(Arc::new(layout)))
    }

    fn actor_wave_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::wave_modifier::WaveLayout>>> {
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            return Ok(None);
        };
        let layout = lycoris_engine::wave_modifier::WaveLayout::from_package(bytes)?;
        Ok(Some(Arc::new(layout)))
    }

    fn actor_object_field_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::animation_driver::ObjectFieldLayout>>> {
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            return Ok(None);
        };
        let layout = lycoris_engine::animation_driver::ObjectFieldLayout::from_package(bytes)?;
        Ok(Some(Arc::new(layout)))
    }

    fn actor_auto_rate_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::auto_rate_named::AutoRateModelLayout>>> {
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            return Ok(None);
        };
        let layout = lycoris_engine::auto_rate_named::AutoRateModelLayout::from_package(bytes)?;
        Ok(Some(Arc::new(layout)))
    }

    fn actor_precreated_collision_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<
        Option<Arc<lycoris_engine::animation_precreate::collision::CollisionControllerLayout>>,
    > {
        let key: ModelKey = (disk.0, selector);
        if !self.model_slots.contains_key(&key) {
            let _ = self.package_facts_for(disk, selector)?;
        }
        let Some(slot) = self.model_slots.get(&key).copied().flatten() else {
            return Ok(None);
        };
        let address: vfs::Address = format!("{}#0.{slot}/2~0", disk.0)
            .parse()
            .map_err(io::Error::other)?;
        let Self {
            source,
            datacenter,
            packing_files,
            ..
        } = self;
        let mut reader = match datacenter.take() {
            Some(center) => vfs::Vfs::with_center(source.as_ref(), DECODE_LIMIT, center),
            None => vfs::Vfs::new(source.as_ref(), DECODE_LIMIT),
        };
        let bytes = Self::read_character_vfs(packing_files, &mut reader, &address);
        *datacenter = reader.into_center();
        let layout = lycoris_engine::animation_precreate::collision::CollisionControllerLayout
            ::from_rta_bytes(&bytes?)?;
        Ok(Some(Arc::new(layout)))
    }

    fn actor_precreated_modifier_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<lycoris_engine::animation_precreate::modifiers::ModifierModelLayout>>>
    {
        let Some(bytes) = self.model_chain_for(disk, selector)? else {
            return Ok(None);
        };
        let layout =
            lycoris_engine::animation_precreate::modifiers::ModifierModelLayout::from_package(
                bytes,
            )?;
        Ok(Some(Arc::new(layout)))
    }

    fn particle_pack(&mut self, package: DiskIndex) -> io::Result<Option<ParticlePack>> {
        let Some(bytes) = self.model_chain(package)? else {
            self.pack_misses += 1;
            return Ok(None);
        };
        let Ok(segments) = chain::segments(bytes, SEGMENT_LIMIT) else {
            self.pack_misses += 1;
            return Ok(None);
        };
        let tree = segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .and_then(|segment| ssf::parse(segment, NODE_LIMIT, NODE_LIMIT).ok());
        let limits = fisp::Limits::default();
        let mut pack = ParticlePack::default();
        for (index, segment) in segments.iter().enumerate() {
            if segment.magic != fisp::EMITTER_MAGIC {
                continue;
            }
            let mut diagnostics = Vec::new();
            let parameters =
                lycoris_engine::particles::parameters::decode(segment.payload(), &mut diagnostics);
            let Ok(Some(parameters)) = parameters else {
                pack.refused += 1;
                continue;
            };
            let (sequence, loop_mode) = emitter_sequence(bytes, segment, limits)?;
            let node_name = tree.as_ref().and_then(|tree| {
                tree.nodes.iter().find_map(|node| {
                    if node.referenced_segment(&segments).ok().flatten() != Some(index) {
                        return None;
                    }
                    let source = node.name?;
                    let mut name = [0u8; TRACK_NAME_BYTES];
                    for (slot, byte) in name.iter_mut().zip(source.iter().take(TRACK_NAME_BYTES)) {
                        *slot = *byte;
                    }
                    Some(name)
                })
            });
            pack.emitters.push(ParticleEmitterSpec {
                parameters,
                sequence,
                loop_mode,
                node_name,
                segment_offset: segment.offset,
            });
        }
        if pack.emitters.is_empty() && pack.refused == 0 {
            self.pack_misses += 1;
            return Ok(None);
        }
        self.pack_hits += 1;
        self.pack_emitters += pack.emitters.len() as u64;
        self.pack_refused += pack.refused as u64;
        Ok(Some(pack))
    }

    fn voice_length(
        &mut self,
        alias: u32,
    ) -> io::Result<Option<lycoris_engine::world::VoiceLength>> {
        // Story lines are sound kind 3; the plan says whose line this is.
        if let Some(primary) = self.voices_primary.as_mut()
            && self.voice_plan.uses_other(3, alias)
        {
            return primary.length(alias);
        }
        let Self { source, voices, .. } = self;
        voices.length(source.as_ref(), alias)
    }

    fn primary_voice_source(&self) -> Option<std::path::PathBuf> {
        self.voices_primary
            .as_ref()
            .map(|source| source.path().to_path_buf())
    }

    fn primary_voice_plan(&self) -> lycoris_formats::voice_cast::VoicePlan {
        self.voice_plan.clone()
    }

    fn set_primary_voice_source(
        &mut self,
        path: Option<&Path>,
        plan: &lycoris_formats::voice_cast::VoicePlan,
    ) -> io::Result<()> {
        self.voice_plan.clone_from(plan);
        if self
            .voices_primary
            .as_ref()
            .map(voice_source::SecondaryVoiceSource::path)
            == path
        {
            return Ok(());
        }
        self.voices_primary = match path {
            Some(path) => Some(voice_source::SecondaryVoiceSource::open(path)?),
            None => None,
        };
        Ok(())
    }

    /// The longest take of this alias among the recording tracks: each
    /// track's from the other source or the game's own, as its plan says.
    /// `Ok(None)` when no track is on, the answer every other run gets.
    fn voice_length_secondary(
        &mut self,
        alias: u32,
    ) -> io::Result<Option<lycoris_engine::world::VoiceLength>> {
        let Self {
            source,
            voices,
            voices_secondary,
            recording_plans,
            ..
        } = self;
        let Some(second) = voices_secondary.as_mut() else {
            return Ok(None);
        };
        let routes = recording_plans
            .iter()
            .flatten()
            .map(|plan| plan.uses_other(3, alias));
        let (mut other, mut own) = (false, false);
        for uses_other in routes {
            other |= uses_other;
            own |= !uses_other;
        }
        let other = if other { second.length(alias)? } else { None };
        let own = if own {
            voices.length(source.as_ref(), alias)?
        } else {
            None
        };
        Ok(match (other, own) {
            (Some(other), Some(own)) => Some(if own.ticks() > other.ticks() {
                own
            } else {
                other
            }),
            (other, own) => other.or(own),
        })
    }

    fn voice_lip(
        &mut self,
        alias: u32,
    ) -> io::Result<Option<lycoris_engine::world::VoiceLipEnvelope>> {
        // The mouth follows the take that plays: a line the plan gives the
        // other voice source (Voice Language Japanese, the mixes, Custom)
        // moves to that release's own keys, as `voice_length` does.
        // A line that source does not carry keeps the loaded disc's.
        if let Some(primary) = self.voices_primary.as_mut()
            && self.voice_plan.uses_other(3, alias)
            && primary.length(alias)?.is_some()
        {
            return primary.lip(alias);
        }
        let Self { source, voices, .. } = self;
        voices.lip(source.as_ref(), alias)
    }

    fn ez_motion(
        &mut self,
        _disk: DiskIndex,
        request: u8,
        group: u8,
        slots: &[Option<u32>],
    ) -> io::Result<Option<EzResolution>> {
        let Some(motion) = lycoris_assets::motion::ez_motion(request) else {
            self.ez_misses += 1;
            return Ok(None);
        };
        let (kind, processor) = match motion.processor {
            lycoris_assets::motion::EzProcessor::Field => (
                lycoris_assets::motion::AnimationKind::FieldBasic,
                EzProcessor::Field,
            ),
            lycoris_assets::motion::EzProcessor::Battle => (
                lycoris_assets::motion::AnimationKind::BattleBasic,
                EzProcessor::Battle,
            ),
        };

        let variant_group = if group != 0 { group } else { motion.group };
        let index = lycoris_assets::motion::motion_real_id(
            kind,
            u32::from(motion.motion),
            u32::from(variant_group),
        );
        let Some((slot, set)) =
            lycoris_engine::animation_request_scheduler::ez_active_slot(slots, request)
        else {
            // With no set of the row's kind, the lasting switch fails to set an
            // active slot by type and the active slot becomes 0, yet the
            // lasting group switch still records the motion. The processor then
            // runs it on slot 0's set when that is a field or battle set, and
            // on nothing otherwise.
            let fallback = lycoris_engine::animation_request_scheduler::active_resolution(
                0,
                slots,
                motion.motion,
                variant_group,
            );
            if fallback.is_some() {
                self.ez_hits += 1;
            } else {
                self.ez_misses += 1;
            }
            return Ok(fallback);
        };
        self.ez_hits += 1;
        Ok(Some(EzResolution {
            processor,
            motion: motion.motion,
            group: variant_group,
            index,
            set,
            slot,
        }))
    }
}

fn sample_root_only_into(
    animation: &lycoris_formats::fas::Animation<'_>,
    frame: f32,
    entries: &[(usize, usize)],
    nonnegative_already_applied: bool,
    pose: &mut Pose,
    scratch: &mut Scratch,
    entry_frames: Option<&[Vec<Option<f32>>]>,
) -> io::Result<()> {
    if pose.tracks() != animation.tracks.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "root-only pose was prepared for a different package",
        ));
    }
    pose.clear();
    for &(track_index, channel_index) in entries {
        let channel = animation
            .tracks
            .get(track_index)
            .and_then(|track| track.channels.get(channel_index))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "root-only entry outside source animation",
                )
            })?;
        if channel.key_count <= 0 || (channel.per_object_flag != 0 && nonnegative_already_applied) {
            continue;
        }
        let Some(frame) = entry_frames.map_or(Some(frame), |rows| rows[track_index][channel_index])
        else {
            continue;
        };
        let sample = match lycoris_assets::animation::try_sample_channel(channel, frame, scratch) {
            Ok(sample) => sample,
            Err(lycoris_assets::animation::SampleError::Storage) => {
                return Err(lycoris_assets::animation::SampleError::Storage.into());
            }
            Err(lycoris_assets::animation::SampleError::Refused(reason)) => {
                pose.push_refusal(lycoris_assets::animation::Refused {
                    track: track_index,
                    channel: channel_index,
                    type_id: channel.type_id,
                    reason,
                });
                continue;
            }
        };
        pose.write_sample(track_index, channel_index, channel, sample);
    }
    Ok(())
}

fn sample_second_controller_into(
    animation: &lycoris_formats::fas::Animation<'_>,
    frame: f32,
    include_script_only: bool,
    nonnegative_already_applied: bool,
    pose: &mut Pose,
    scratch: &mut Scratch,
    entry_frames: Option<&[Vec<Option<f32>>]>,
) -> io::Result<()> {
    if pose.tracks() != animation.tracks.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pose was prepared for a different package",
        ));
    }
    pose.clear();
    for (track_index, track) in animation.tracks.iter().enumerate() {
        if track.script_only() && !include_script_only {
            continue;
        }
        for (channel_index, channel) in track.channels.iter().enumerate() {
            if channel.per_object_flag != 0 && nonnegative_already_applied {
                continue;
            }
            let Some(frame) =
                entry_frames.map_or(Some(frame), |rows| rows[track_index][channel_index])
            else {
                continue;
            };

            if channel.type_id == 36 {
                pose.write_sample(
                    track_index,
                    channel_index,
                    channel,
                    lycoris_assets::animation::Sample::Scalar(frame),
                );
                continue;
            }
            let sample =
                match lycoris_assets::animation::try_sample_channel(channel, frame, scratch) {
                    Ok(sample) => sample,
                    Err(lycoris_assets::animation::SampleError::Storage) => {
                        return Err(lycoris_assets::animation::SampleError::Storage.into());
                    }
                    Err(lycoris_assets::animation::SampleError::Refused(reason)) => {
                        pose.push_refusal(lycoris_assets::animation::Refused {
                            track: track_index,
                            channel: channel_index,
                            type_id: channel.type_id,
                            reason,
                        });
                        continue;
                    }
                };
            pose.write_sample(track_index, channel_index, channel, sample);
        }
    }
    Ok(())
}

/// Classify only sampled channels on a bound actor row. This metadata is
/// consumed under the animation driver's policy after the provider returns;
/// direct inspection and explicit preview can still inspect the sampled pose.
fn unsupported_actor_pose_channel(
    animation: &lycoris_formats::fas::Animation<'_>,
    sampled: &Pose,
    out: &ActorPose,
) -> Option<lycoris_engine::animation_driver::PoseChannelGap> {
    use lycoris_engine::animation_driver::PoseChannelGap;
    for scalar in sampled.scalars() {
        if out.row(scalar.track).is_none() {
            continue;
        }
        let axis = animation
            .tracks
            .get(scalar.track)
            .and_then(|track| track.channels.get(scalar.channel))
            .map(|channel| usize::from(channel.axis & 0xf));
        // Type40/41's runtime axis nibble selects one lane of the renderer
        // quad. Values outside the four-lane object have no supported host
        // destination; the valid lanes are preserved in colour_writes.
        if matches!(scalar.type_id, 40 | 41) && !axis.is_some_and(|lane| lane < 4) {
            return Some(PoseChannelGap {
                finding: "AC02",
                channel: scalar.type_id,
                track: scalar.track,
            });
        }
    }
    None
}

/// Copy one sampled `lycoris_assets` pose into the engine's published storage.
///
/// The per-axis lanes are copied into their own slots and **never** folded into
/// the whole position, so partial updates preserve every unaffected lane.
fn copy_pose(
    animation: &lycoris_formats::fas::Animation<'_>,
    sampled: &Pose,
    out: &mut ActorPose,
) -> io::Result<()> {
    for track in 0..sampled.tracks() {
        let Some(row) = out.row_mut(track) else {
            continue;
        };
        row.position = sampled.position(track);
        row.rotation = sampled.rotation(track);
        row.scale = sampled.scale(track);
        row.position_axis = sampled.position_axis(track);
        row.rotation_axis = sampled.rotation_axis(track);

        if let Some(rotation) =
            lycoris_assets::animation::rotation_axis_quaternion(row.rotation_axis)?
        {
            row.rotation = Some(rotation);
        }
    }

    for value in sampled.named_values() {
        if let Some(row) = out.row_mut(value.track) {
            row.link_parent_name = Some(value.name);
        }
    }
    // F0..F3 bypass FSS node transforms entirely. The sampler retains each
    // numeric entry separately so no collision volume value is folded into a
    // TrackPose row or lost when one track carries several channels.
    for sample in sampled.collision_values() {
        let value = match sample.value {
            lycoris_assets::animation::CollisionSample::Scalar(value) => {
                lycoris_engine::animation_precreate::collision::CollisionWriteValue::Scalar(value)
            }
            lycoris_assets::animation::CollisionSample::Vector(value) => {
                lycoris_engine::animation_precreate::collision::CollisionWriteValue::Vector(value)
            }
            lycoris_assets::animation::CollisionSample::Quaternion(value) => {
                lycoris_engine::animation_precreate::collision::CollisionWriteValue::Quaternion(
                    value,
                )
            }
        };
        out.push_collision_write(
            lycoris_engine::animation_precreate::collision::CollisionWrite {
                track: sample.track,
                channel: sample.channel,
                value,
            },
        )?;
    }

    let scalars = sampled.scalars();
    let raws = sampled.raw_values();
    let (mut si, mut ri) = (0usize, 0usize);
    loop {
        while si < scalars.len() && !matches!(scalars[si].type_id, 14 | 15) {
            si += 1;
        }
        while ri < raws.len() && !matches!(raws[ri].type_id, 7..=9) {
            ri += 1;
        }
        let scalar = scalars.get(si);
        let raw = raws.get(ri);
        let take_scalar = match (scalar, raw) {
            (Some(scalar), Some(raw)) => (scalar.track, scalar.channel) <= (raw.track, raw.channel),
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if take_scalar {
            let scalar = scalar.unwrap();
            si += 1;
            let lane = animation
                .tracks
                .get(scalar.track)
                .and_then(|track| track.channels.get(scalar.channel))
                .map_or(usize::MAX, |channel| usize::from(channel.axis & 15));
            if let Some(row) = out.row_mut(scalar.track)
                && let Some(slot) = row.scale_axis.get_mut(lane)
            {
                *slot = Some(scalar.value);
            }
        } else {
            let raw = raw.unwrap();
            ri += 1;
            let lycoris_assets::animation::RawSample::Vector(value) = raw.value else {
                continue;
            };
            if let Some(row) = out.row_mut(raw.track) {
                row.scale = Some(value);
                row.scale_axis = [None; 3];
            }
        }
    }

    let scalars = sampled.scalars();
    let raws = sampled.raw_values();
    let (mut si, mut ri) = (0usize, 0usize);
    while si < scalars.len() || ri < raws.len() {
        let scalar_key = scalars.get(si).map(|value| (value.track, value.channel));
        let raw_key = raws.get(ri).map(|value| (value.track, value.channel));
        if scalar_key.is_some() && (raw_key.is_none() || scalar_key <= raw_key) {
            let Some(scalar) = scalars.get(si) else {
                break;
            };
            si += 1;
            if matches!(
                scalar.type_id,
                90 | 91..=94 | 98 | 115..=118 | 265 | 267
                    | 155..=156
                    | 159..=176
                    | 179..=180
                    | 183..=184
                    | 187..=188
            ) {
                out.push_particle_write(lycoris_engine::animation_driver::TrackParticleWrite {
                    track: scalar.track,
                    channel: scalar.channel,
                    write: lycoris_engine::world::map_particles::ParticleWrite::Scalar {
                        id: scalar.type_id,
                        value: scalar.value,
                    },
                })?;
            }
            continue;
        }
        let Some(raw) = raws.get(ri) else { break };
        ri += 1;
        if !matches!(
            raw.type_id,
            95..=96 | 111..=114 | 136 | 153..=154 | 157..=158 | 177..=178 | 181..=182 | 185..=186
        ) {
            continue;
        }
        let lycoris_assets::animation::RawSample::Vector(value) = raw.value else {
            continue;
        };
        out.push_particle_write(lycoris_engine::animation_driver::TrackParticleWrite {
            track: raw.track,
            channel: raw.channel,
            write: lycoris_engine::world::map_particles::ParticleWrite::Vector {
                id: raw.type_id,
                value,
            },
        })?;
    }
    // The object writers address fields on the bound object rather
    // than on a named TrackPose row. Preserve their exact entry identities
    // for the bound object's writer and complement capture.
    for scalar in sampled.scalars() {
        if matches!(scalar.type_id, 16..=24 | 45..=47) {
            out.push_object_write(lycoris_engine::animation_driver::ObjectWrite {
                track: scalar.track,
                channel: scalar.channel,
                type_id: scalar.type_id,
                value: scalar.value,
            })?;
        }
    }

    let scalars = sampled.scalars();
    let raws = sampled.raw_values();
    let (mut si, mut ri) = (0usize, 0usize);
    loop {
        while si < scalars.len() && !matches!(scalars[si].type_id, 30..=36 | 62..=78) {
            si += 1;
        }
        while ri < raws.len() && !(62..=78).contains(&raws[ri].type_id) {
            ri += 1;
        }
        let scalar = scalars.get(si);
        let raw = raws.get(ri);
        let take_scalar = match (scalar, raw) {
            (None, None) => break,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(scalar), Some(raw)) => (scalar.track, scalar.channel) <= (raw.track, raw.channel),
        };
        let write = if take_scalar {
            let scalar = scalar.unwrap();
            si += 1;
            lycoris_engine::animation_driver::ModifierWrite {
                track: scalar.track,
                channel: scalar.channel,
                type_id: scalar.type_id,
                value: lycoris_engine::animation_driver::ModifierWriteValue::Scalar(scalar.value),
            }
        } else {
            let raw = raw.unwrap();
            ri += 1;
            let lycoris_assets::animation::RawSample::Vector(value) = raw.value else {
                continue;
            };
            lycoris_engine::animation_driver::ModifierWrite {
                track: raw.track,
                channel: raw.channel,
                type_id: raw.type_id,
                value: lycoris_engine::animation_driver::ModifierWriteValue::Vector(value),
            }
        };
        out.push_modifier_write(write)?;
    }

    let colour_scalars = sampled.scalars();
    let colour_raws = sampled.raw_values();
    let (mut colour_scalar, mut colour_raw) = (0usize, 0usize);
    loop {
        while colour_scalar < colour_scalars.len()
            && !matches!(colour_scalars[colour_scalar].type_id, 40..=44)
        {
            colour_scalar += 1;
        }
        while colour_raw < colour_raws.len() && !matches!(colour_raws[colour_raw].type_id, 37..=39)
        {
            colour_raw += 1;
        }
        let scalar = colour_scalars.get(colour_scalar);
        let raw = colour_raws.get(colour_raw);
        let take_scalar = match (scalar, raw) {
            (None, None) => break,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(scalar), Some(raw)) => (scalar.track, scalar.channel) <= (raw.track, raw.channel),
        };
        if take_scalar {
            let scalar = scalar.unwrap();
            colour_scalar += 1;
            let lane = if matches!(scalar.type_id, 40 | 41) {
                let Some(lane) = animation
                    .tracks
                    .get(scalar.track)
                    .and_then(|track| track.channels.get(scalar.channel))
                    .map(|channel| usize::from(channel.axis & 0x0f))
                    .filter(|lane| *lane < 4)
                else {
                    continue;
                };
                lane
            } else {
                3
            };
            let mut value = [1.0; 4];
            value[lane] = scalar.value;
            out.push_colour_write(lycoris_engine::animation_colour::ColourWrite {
                track: scalar.track,
                channel: scalar.channel,
                value,
                lanes: 1u8 << lane,
            })?;
        } else {
            let raw = raw.unwrap();
            colour_raw += 1;
            let lycoris_assets::animation::RawSample::Vector(value) = raw.value else {
                continue;
            };
            out.push_colour_write(lycoris_engine::animation_colour::ColourWrite {
                track: raw.track,
                channel: raw.channel,
                value: [value[0], value[1], value[2], 1.0],
                lanes: 0b0111,
            })?;
        }
    }

    for scalar in sampled.scalars() {
        let Some(row) = out.row_mut(scalar.track) else {
            continue;
        };
        match scalar.type_id {
            16..=18 => row.target_roll = Some(scalar.value),
            22..=24 => row.visibility = Some(scalar.value),
            42..=44 => {
                if let Some(lane) = row.colour_rate.get_mut(3) {
                    *lane = scalar.value;
                    row.colour_rate_written = true;
                    row.colour_rate_lanes |= 0b1000;
                }
            }

            91 | 92 => row.emit_rate = Some(scalar.value),
            93 | 94 => row.emit_random = Some(scalar.value),

            48..=50 => row.light_intensity = Some(scalar.value),

            65..=67 => {
                let lane = animation
                    .tracks
                    .get(scalar.track)
                    .and_then(|track| track.channels.get(scalar.channel))
                    .map_or(usize::MAX, |channel| usize::from(channel.axis & 0xf));
                if let Some(slot) = row.uv_modifier.get_mut(lane) {
                    *slot = Some(scalar.value);
                }
            }

            249..=260 => {
                let lane = usize::from(scalar.type_id.saturating_sub(249).unsigned_abs()) / 3;
                if let Some(slot) = row.uv_shift.get_mut(lane) {
                    *slot = Some(scalar.value);
                }
            }

            0x117 | 0x118 => row.dynamics_blend = Some(scalar.value),

            323 => row.collision_friction = Some(scalar.value),
            _ => {}
        }
    }

    for scalar in sampled.scalars() {
        if !(62..=64).contains(&scalar.type_id) {
            continue;
        }
        let Some(parameter) = animation
            .tracks
            .get(scalar.track)
            .and_then(|track| track.channels.get(scalar.channel))
            .and_then(|channel| channel.parameter.get(..4))
        else {
            continue;
        };
        let mut word = [0u8; 4];
        word.copy_from_slice(parameter);
        out.push_morph_write(lycoris_engine::animation_driver::TrackMorphWrite {
            track: scalar.track,
            channel: scalar.channel,
            target_id: u32::from_le_bytes(word),
            weight: scalar.value,
        })?;
    }

    for raw in sampled.raw_values() {
        if !(37..=39).contains(&raw.type_id) {
            continue;
        }
        let lycoris_assets::animation::RawSample::Vector(value) = raw.value else {
            continue;
        };
        let Some(row) = out.row_mut(raw.track) else {
            continue;
        };
        row.colour_rate[..3].copy_from_slice(&value);
        row.colour_rate_written = true;
        row.colour_rate_lanes |= 0b0111;
    }

    let scalars = sampled.scalars();
    let raws = sampled.raw_values();
    let (mut si, mut ri) = (0usize, 0usize);
    loop {
        while si < scalars.len() && !matches!(scalars[si].type_id, 54 | 55) {
            si += 1;
        }
        while ri < raws.len() && !matches!(raws[ri].type_id, 51..=53) {
            ri += 1;
        }
        let scalar = scalars.get(si);
        let raw = raws.get(ri);
        let take_scalar = match (scalar, raw) {
            (None, None) => break,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(scalar), Some(raw)) => (scalar.track, scalar.channel) <= (raw.track, raw.channel),
        };
        if take_scalar {
            let scalar = scalar.unwrap();
            si += 1;
            let lane = animation
                .tracks
                .get(scalar.track)
                .and_then(|track| track.channels.get(scalar.channel))
                .map_or(usize::MAX, |channel| usize::from(channel.axis & 0xf));
            if let Some(row) = out.row_mut(scalar.track)
                && let Some(slot) = row.light_colour.get_mut(lane)
            {
                *slot = Some(scalar.value);
            }
        } else {
            let raw = raw.unwrap();
            ri += 1;
            let lycoris_assets::animation::RawSample::Vector(value) = raw.value else {
                continue;
            };
            if let Some(row) = out.row_mut(raw.track) {
                for (slot, lane) in row.light_colour.iter_mut().zip(value) {
                    *slot = Some(lane);
                }
            }
        }
    }
    // TrackPose remains a flattened compatibility view. Reapply the exact
    // ordered sidecar last so a component following a wide RGB controller
    // wins only its named lane, including type40/41's runtime axis.
    for index in 0..out.colour_writes().len() {
        let write = out.colour_writes()[index];
        let Some(row) = out.row_mut(write.track) else {
            continue;
        };
        for lane in 0..4 {
            if write.lanes & (1 << lane) != 0 {
                row.colour_rate[lane] = write.value[lane];
                row.colour_rate_lanes |= 1 << lane;
                row.colour_rate_written = true;
            }
        }
    }

    let scalars = sampled.scalars();
    let raws = sampled.raw_values();
    let (mut si, mut ri) = (0usize, 0usize);
    loop {
        // Skip to the next entry of each list that is one of these ids.
        while si < scalars.len()
            && !matches!(scalars.get(si).map(|value| value.type_id), Some(71..=75))
        {
            si += 1;
        }
        while ri < raws.len()
            && !raws
                .get(ri)
                .is_some_and(|value| (68..=70).contains(&value.type_id))
        {
            ri += 1;
        }
        let scalar = scalars.get(si);
        let raw = raws.get(ri);
        let take_scalar = match (scalar, raw) {
            (None, None) => break,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(scalar), Some(raw)) => (scalar.track, scalar.channel) <= (raw.track, raw.channel),
        };
        let (track, lanes) = if take_scalar {
            let Some(scalar) = scalar else { break };
            si += 1;
            let mut lanes = [None; 4];
            match scalar.type_id {
                71 | 72 => {
                    let Some(axis) = animation
                        .tracks
                        .get(scalar.track)
                        .and_then(|track| track.channels.get(scalar.channel))
                        .map(|channel| channel.axis)
                    else {
                        continue;
                    };
                    let Some(slot) = lanes.get_mut(usize::from(axis & 0xf)) else {
                        continue;
                    };
                    *slot = Some(scalar.value);
                }
                _ => lanes[3] = Some(scalar.value),
            }
            (scalar.track, lanes)
        } else {
            let Some(raw) = raw else { break };
            ri += 1;
            let lycoris_assets::animation::RawSample::Vector(value) = raw.value else {
                continue;
            };
            (
                raw.track,
                [Some(value[0]), Some(value[1]), Some(value[2]), None],
            )
        };
        let Some(row) = out.row_mut(track) else {
            continue;
        };
        for (lane, value) in lanes.into_iter().enumerate() {
            if value.is_some()
                && let Some(slot) = row.rgba.get_mut(lane)
            {
                *slot = value;
            }
        }
    }
    Ok(())
}

fn emitter_sequence(
    package: &[u8],
    segment: &chain::Segment<'_>,
    limits: fisp::Limits,
) -> io::Result<(Vec<fisp::SpriteRecord>, fisp::LoopMode)> {
    let empty = (Vec::new(), fisp::LoopMode::from_byte(0));
    let Ok(Some(texture)) = fisp::emitter_texture(package, segment) else {
        return Ok(empty);
    };
    let Ok(Some(chain)) = fisp::emitter_chain(package, &texture, limits) else {
        return Ok(empty);
    };
    let Some(offset) = chain.fisp else {
        return Ok(empty);
    };
    let Ok(pack) = fisp::parse(package, offset, limits) else {
        return Ok(empty);
    };
    let fisp::Selection::Element(index) = pack.select(texture.texture_id) else {
        return Ok(empty);
    };
    let Some(element) = pack.elements.get(index) else {
        return Ok(empty);
    };
    let Ok(sequence) = element.sequence(0) else {
        return Ok(empty);
    };
    Ok((sequence.to_vec(), element.loop_mode))
}

// Message packets, head-look records and
// the landscape the floor follow queries.
// ---------------------------------------------------------------------------

fn event_file_record(
    source: &dyn AssetSource,
    high: bool,
    file: u32,
) -> io::Result<Option<Vec<u8>>> {
    let index_slot = if high { 9usize } else { 0 };
    let disk = DiskIndex(if high { 187 } else { 186 });
    let file_bytes = match source.size(disk) {
        Ok(0) => return Ok(None),
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let index_disk = DiskIndex(5);
    let index = source.read_range(index_disk, 0, source.size(index_disk)?)?;
    let Some(offset) =
        lycoris_formats::kods::Kods::parse(&index, 0)?.internal_address(index_slot)?
    else {
        return Ok(None);
    };
    let Some(tail) = index.get(offset..) else {
        return Ok(None);
    };
    let directory = if matches!(tail.get(..3), Some(b"SLZ" | b"SLE")) {
        match lycoris_formats::slz::decode_chain(tail, DECODE_LIMIT, SEGMENT_LIMIT)?
            .into_iter()
            .next()
        {
            Some(block) => block,
            None => return Ok(None),
        }
    } else {
        tail.to_vec()
    };
    let entries = lycoris_formats::kods::Kods::parse(&directory, 0)?;
    let Some(span) = entries
        .external_span(file as usize, file_bytes)
        .ok()
        .flatten()
    else {
        return Ok(None);
    };
    if span.end <= span.start || span.end - span.start > DEFAULT_READ_LIMIT {
        return Ok(None);
    }
    Ok(Some(source.read_range(
        disk,
        span.start,
        span.end - span.start,
    )?))
}

/// How many event files one of the two event directories names.
fn event_file_count(source: &dyn AssetSource, high: bool) -> io::Result<usize> {
    let index = source.read_range(DiskIndex(5), 0, source.size(DiskIndex(5))?)?;
    let slot = if high { 9usize } else { 0 };
    let Some(tail) = lycoris_formats::kods::Kods::parse(&index, 0)?
        .internal_address(slot)?
        .and_then(|offset| index.get(offset..))
    else {
        return Ok(0);
    };
    let directory = if matches!(tail.get(..3), Some(b"SLZ" | b"SLE")) {
        lycoris_formats::slz::decode_chain(tail, DECODE_LIMIT, SEGMENT_LIMIT)?
            .into_iter()
            .next()
            .unwrap_or_default()
    } else {
        tail.to_vec()
    };
    Ok(lycoris_formats::kods::Kods::parse(&directory, 0).map_or(0, |entries| entries.count))
}

/// Hand `take` every block of the disc that can hold message text, each as
/// the session reads it: the menus' message files, every script's messages
/// of every event file, every map's message attachment and every
/// character's action messages. A block that cannot be read is passed over.
/// For the upscaled textures' glyph bake: a message collection may carry
/// glyph tiles of its own.
pub fn every_message_block(
    source: &dyn AssetSource,
    mut take: impl FnMut(&[u8]),
) -> io::Result<()> {
    let index = source.read_range(DiskIndex(5), 0, source.size(DiskIndex(5))?)?;
    let top = lycoris_formats::kods::Kods::parse(&index, 0)?;
    if let Some(table) = top.internal_address(item_window::MESSAGE_INDEX_SLOT)? {
        for number in 0..lycoris_formats::kods::Kods::parse(&index, table)?.count {
            if let Some(bytes) = u16::try_from(number)
                .ok()
                .and_then(|number| item_window::read_message_data(source, number).ok())
            {
                take(&bytes);
            }
        }
    }
    for high in [false, true] {
        for file in 0..event_file_count(source, high).unwrap_or(0) {
            let Ok(Some(record)) = event_file_record(source, high, file as u32) else {
                continue;
            };
            let scripts =
                lycoris_formats::kods::Kods::parse(&record, 0).map_or(0, |kods| kods.count);
            for script in 0..scripts {
                if let Ok(Some(bytes)) = event_script_member(&record, script as u32, 1) {
                    take(&bytes);
                }
            }
        }
    }
    for map in 0..1000 {
        let attachment = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            source,
            map,
            DEFAULT_READ_LIMIT as usize,
        )
        .ok()
        .flatten()
        .and_then(|archive| archive.decode_attachment(6, DECODE_LIMIT).ok().flatten());
        if let Some(bytes) = attachment {
            take(&bytes);
        }
    }
    let mut centre = lycoris_formats::datacenter::DataCenter::load(source, DECODE_LIMIT)?;
    let mut reader = vfs::Vfs::new(source, DECODE_LIMIT);
    for disk in source.indices() {
        let Ok(regions) = source
            .size(disk)
            .and_then(|size| centre.regions_of_disk(disk, size))
        else {
            continue;
        };
        for region in regions.into_iter().filter(|region| region.kind == 7) {
            for entry in region.entries.iter().filter(|entry| entry.bytes != 0) {
                if let Ok(bytes) = format!("{}#7.{}", disk.0, entry.slot)
                    .parse::<vfs::Address>()
                    .map_err(io::Error::other)
                    .and_then(|address| reader.read(&address))
                {
                    take(&bytes);
                }
            }
        }
    }
    Ok(())
}

/// One inner `Kods` member of one script inside an event-file record.
///
/// The outer `Kods` addresses the script; the member is an `SLZ`/`SLE` block
/// whose decoded payload is itself a `Kods` — member 0 the `EVD`, member 1 the
/// `RMF1`.
fn event_script_member(record: &[u8], script: u32, member: u32) -> io::Result<Option<Vec<u8>>> {
    let kods = lycoris_formats::kods::Kods::parse(record, 0)?;
    let Some(offset) = (script as usize)
        .lt(&kods.count)
        .then(|| kods.internal_address(script as usize))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let Some(block) = record.get(offset..) else {
        return Ok(None);
    };
    let header = lycoris_formats::slz::Header::parse(block)?;
    let end = 16usize.saturating_add(header.compressed_size as usize);
    let Some(payload) = block.get(16..end) else {
        return Ok(None);
    };
    let mut scratch = Vec::new();
    let payload = if header.encrypted {
        scratch
            .try_reserve_exact(payload.len())
            .map_err(io::Error::other)?;
        scratch.extend_from_slice(payload);
        lycoris_formats::slz::decrypt(&mut scratch);
        scratch.as_slice()
    } else {
        payload
    };
    let inner = lycoris_formats::slz::decode_payload(
        payload,
        header.mode,
        header.raw_size as usize,
        DECODE_LIMIT,
    )?;
    let inner_kods = lycoris_formats::kods::Kods::parse(&inner, 0)?;
    let Some(entry) = inner_kods
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot as u32 == member)
    else {
        return Ok(None);
    };
    Ok(inner
        .get(entry.offset..entry.offset.saturating_add(entry.bytes))
        .map(<[u8]>::to_vec))
}

pub fn message_asset_from_rmf(
    container: &[u8],
    packet: u16,
    build: GameBuild,
) -> io::Result<Option<lycoris_engine::message::MessageAsset>> {
    let Some(at) = lycoris_formats::rmf::find_magic(container) else {
        return Ok(None);
    };
    let Some(payload) = container.get(at..) else {
        return Ok(None);
    };
    use lycoris_formats::rmf::{Options, PacketEnd, Rmf, TableBase};

    let layouts = match build {
        GameBuild::Japan => [TableBase::Japanese, TableBase::English],
        GameBuild::Usa | GameBuild::Debug | GameBuild::Unknown => {
            [TableBase::English, TableBase::Japanese]
        }
    };
    let glyphs = lycoris_formats::rmf::GlyphTable::empty();
    let mut last_error = None;
    let mut chosen = None;
    for table_base in layouts {
        match Rmf::parse(
            payload,
            Options {
                table_base,
                packet_end: PacketEnd::LocalGlyphBlock,
            },
            lycoris_formats::rmf::Limits::default(),
            &glyphs,
        ) {
            Ok(parsed)
                if parsed.diagnostics.is_empty()
                    && parsed
                        .packets
                        .iter()
                        .all(|entry| entry.offset.is_none() || entry.body.is_some()) =>
            {
                chosen = Some(parsed);
                break;
            }
            Ok(_) => {
                last_error = Some(invalid(format!(
                    "RMF {:?} packet table failed structural validation",
                    table_base
                )));
            }
            Err(error) => last_error = Some(error),
        }
    }
    let parsed = match chosen {
        Some(parsed) => parsed,
        None => {
            return Err(
                last_error.unwrap_or_else(|| invalid("RMF has no valid packet table".to_owned()))
            );
        }
    };
    let Some(selected) = parsed.packets.get(usize::from(packet)) else {
        return Ok(None);
    };
    if selected.offset.is_none() || selected.raw.is_empty() {
        return Ok(None);
    }
    let packet_bytes: Arc<[u8]> = Arc::from(selected.raw);
    let decoded = lycoris_engine::message::MessagePacket::parse(
        usize::from(packet),
        &packet_bytes,
        lycoris_engine::message::PageStyle::default(),
        lycoris_engine::world::talk::MAX_PACKET_TOKENS,
    )?;
    let mut simple_packets = std::collections::BTreeMap::new();
    for token in &decoded.tokens {
        if token.dispatch() != Some(0x1E) || token.byte(4).unwrap_or(0) & 3 < 2 {
            continue;
        }
        let index = token.half(8).unwrap_or(0);
        let Some(entry) = parsed.packets.get(usize::from(index)) else {
            continue;
        };
        if entry.offset.is_none() || entry.raw.is_empty() {
            continue;
        }

        if lycoris_engine::message::MessagePacket::parse(
            usize::from(index),
            entry.raw,
            lycoris_engine::message::PageStyle::default(),
            lycoris_engine::world::talk::MAX_PACKET_TOKENS,
        )
        .is_ok()
        {
            simple_packets.insert(index, Arc::from(entry.raw));
        }
    }
    let local_tiles = (parsed.header.unknown_08 != 0)
        .then(|| usize::try_from(parsed.header.unknown_0c).ok())
        .flatten()
        .and_then(|offset| payload.get(offset..))
        .filter(|block| !block.is_empty() && block.get(..3) != Some(b"SLZ"))
        .map(|block| {
            lycoris_formats::font::TilePage::new(
                0,
                0,
                lycoris_formats::font::TileOrigin::MessageLocalBlock,
                block,
                &lycoris_formats::font::Limits::default(),
            )
            .map(Arc::new)
        })
        .transpose()?;
    Ok(Some(lycoris_engine::message::MessageAsset {
        resource_bytes: Some(Arc::from(container)),
        packet: packet_bytes,
        simple_packets: Arc::new(simple_packets),
        local_tiles,
        table_base: Some(parsed.header.table_base),
    }))
}

fn character_walk(
    model: &[u8],
    collision: &[u8],
) -> Option<lycoris_engine::character_display::CharacterWalk> {
    let segments = chain::segments(model, SEGMENT_LIMIT).ok()?;
    let marker_y = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .find_map(|segment| {
            let tree = ssf::parse(segment, NODE_LIMIT, SSF_COMMAND_LIMIT).ok()?;
            tree.nodes.iter().find_map(|node| {
                (node.name.is_some_and(|name| {
                    let end = name
                        .iter()
                        .position(|byte| *byte == 0)
                        .unwrap_or(name.len());
                    name.get(..end) == Some(b"MoveAtr".as_slice())
                }))
                .then(|| node.local_transform().ok().map(|local| local.position[1]))
                .flatten()
            })
        })?;
    // VFS member reads retain the RTA segment header but may omit its padded
    // terminal span; the parser consumes the root payload after that header.
    let payload = collision
        .get(0..4)
        .is_some_and(|magic| magic == b"RTA\0")
        .then(|| collision.get(16..))
        .flatten()
        .unwrap_or(collision);
    let tree = lycoris_formats::rta::parse(payload, NODE_LIMIT, NODE_LIMIT).ok()?;
    for (index, node) in tree.nodes.iter().enumerate() {
        if node.broad_channel & 0x10 == 0
            || node.reserved_b != 0
            || tree.name_of(index).ok()?.text() != b"MoveAtr"
        {
            continue;
        }
        let start = usize::try_from(node.volume_index).ok()?;
        for volume in tree.volumes.get(start..)? {
            if volume.kind() < 2 && !volume.disabled() {
                let (height, radius) = if volume.kind() == 0 {
                    (
                        2.0 * volume.extent[1],
                        volume.extent[0].hypot(volume.extent[2]) + 4.0,
                    )
                } else {
                    let radius = volume.centre[3];
                    (-volume.centre[1] + marker_y + radius, radius)
                };
                return Some(lycoris_engine::character_display::CharacterWalk {
                    height,
                    radius,
                    half_x: volume.extent[0],
                    half_z: volume.extent[2],
                    kind: volume.kind(),

                    centre_x: volume.centre[0].trunc(),
                    centre_z: volume.centre[2].trunc(),
                });
            }
            if volume.last() {
                break;
            }
        }
    }
    None
}

fn morph_target_ids(package: &[u8]) -> Vec<u32> {
    lycoris_assets::morph::face_morph_ids(package, SEGMENT_LIMIT, NODE_LIMIT, SSF_COMMAND_LIMIT)
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "../tests/unit/lib/script_file_readiness_tests.rs"]
mod script_file_readiness_tests;

#[cfg(test)]
#[path = "../tests/unit/lib/camera_parent_tests.rs"]
mod camera_parent_tests;

#[cfg(test)]
#[path = "../tests/unit/lib/character_pose_tests.rs"]
mod character_pose_tests;

#[cfg(test)]
#[path = "../tests/unit/lib/voice_lip_tests.rs"]
mod voice_lip_tests;

#[cfg(test)]
#[path = "../tests/unit/lib/packing_member_consumer_tests.rs"]
mod packing_member_consumer_tests;

#[cfg(test)]
#[path = "../tests/unit/lib/message_asset_tests.rs"]
mod message_asset_tests;
