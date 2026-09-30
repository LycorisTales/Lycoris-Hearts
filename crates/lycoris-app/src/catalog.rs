use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::{
    build,
    catalog::{Category, CharaAttrData, Classification, Confirmation, PackageFacts},
    chain,
    datacenter::{self, DataCenter},
    fas, fps,
    kods::Kods,
    physique,
    source::AssetSource,
    ssf, texture, vfs,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

/// Segment/record budgets. A package needing more is a finding, not a reason
/// to widen these.
const SEGMENT_LIMIT: usize = 65536;
const NODE_LIMIT: usize = 65536;

/// What the source says it is, from `build::identify` evidence only.
#[derive(Debug, Clone)]
pub struct SourceIdentity {
    pub path: String,
    pub build: String,
    /// The same answer as `build`, kept typed for `catalog::classify`.
    pub build_kind: GameBuild,
    pub product_code: String,
    pub save_namespace: Option<String>,
    pub evidence: Vec<String>,
}

/// Identify `source` from its own bytes. Never from its file name.
pub fn identify(source: &dyn AssetSource, path: &str) -> io::Result<SourceIdentity> {
    let identity = build::identify(source)?;
    Ok(SourceIdentity {
        path: path.to_owned(),
        build: format!("{:?}", identity.build),
        build_kind: identity.build,
        product_code: identity.product_code,
        save_namespace: identity.save_namespace,
        evidence: identity
            .evidence
            .into_iter()
            .map(|item| format!("{} — {}", item.product_code, item.origin))
            .collect(),
    })
}

/// One kind-0 entity package, as the datacenter addresses it.
#[derive(Debug, Clone)]
pub struct ModelRow {
    pub entity: u32,
    pub disk: u32,
    pub slot: usize,

    pub address: String,
    pub stored_bytes: u64,
    /// What loader formula addresses this file, from `lycoris_formats::catalog`.
    pub classification: Classification,
    /// The shipped item-parameter table names this entity as an equipment
    /// model, after the engine's own range gate.
    pub named_by_item_table: bool,
    /// The entity's own written name, read from the game's roster tables —
    /// disc file 18 for a character and disc file 19 for an enemy
    /// (`lycoris_session_assets::item_names`). `None` for a row the game does
    /// not name, and for every category that has no name table.
    pub name: Option<String>,
    /// Filled by the structure scan; `None` until the package has been read.
    pub structure: Option<ModelStructure>,
    pub error: Option<String>,
}

/// Cheap structural summary: segment tags only, no texture decoding, plus the
/// CharaAttrData header the modelling entry's own Kods slot 0 carries.
#[derive(Debug, Clone, Default)]
pub struct ModelStructure {
    pub decoded_bytes: usize,
    pub segments: usize,
    pub tags: BTreeMap<String, usize>,
    pub face_data: Option<CharaAttrData>,
}

impl ModelStructure {
    pub fn count(&self, tag: &str) -> usize {
        self.tags.get(tag).copied().unwrap_or(0)
    }
    /// `LCTP` emitter segments, the particle path's only input.
    pub fn emitters(&self) -> usize {
        self.count("LCTP")
    }
}

impl ModelRow {
    /// Case-insensitive match over id, address and segment counts, so
    /// `fps:3`, `1585`, `#0.1` and `segments:9` all select rows.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_ascii_lowercase();
        if query.is_empty() {
            return true;
        }
        query.split_whitespace().all(|term| {
            if let Some((key, value)) = term.split_once(':') {
                let count = match key {
                    "segments" => self.structure.as_ref().map(|s| s.segments),
                    "entity" => Some(self.entity as usize),
                    "disk" => Some(self.disk as usize),
                    "slot" => Some(self.slot),
                    tag => self
                        .structure
                        .as_ref()
                        .map(|s| s.count(&tag.to_ascii_uppercase())),
                };
                return match (count, value.parse::<usize>()) {
                    (Some(count), Ok(wanted)) => count == wanted,
                    (Some(count), Err(_)) => value == "*" && count > 0,
                    (None, _) => false,
                };
            }
            self.address.to_ascii_lowercase().contains(term)
                || self.entity.to_string().contains(term)
                || self.category_id().is_some_and(|id| id.to_string() == term)
                || self
                    .name
                    .as_ref()
                    .is_some_and(|name| name.to_ascii_lowercase().contains(term))
        })
    }
    pub fn category(&self) -> Category {
        self.classification.category
    }

    pub fn group(&self) -> Option<usize> {
        lycoris_formats::datacenter::entity_lookup(self.entity).map(|location| location.group)
    }
    /// The number the loader uses inside this category, `id - bias`: Jack is
    /// Character 1, disk 1985 is Weapon 46.
    pub fn category_id(&self) -> Option<u32> {
        self.classification.id_in_category
    }
    /// A short name for one row: the category and the id inside it. It is the
    /// engine's own number, not a community label.
    pub fn category_label(&self) -> String {
        match self.category_id() {
            Some(id) => format!("{} {id}", self.classification.category.singular()),
            None => self.classification.category.singular().to_owned(),
        }
    }
    /// The row's heading: the game's own name for it when the roster tables
    /// give one, and always the engine's own category and number as well, so a
    /// name never replaces the number the loader uses.
    pub fn name_label(&self) -> String {
        match &self.name {
            Some(name) => format!("{name}  ·  {}", self.category_label()),
            None => self.category_label(),
        }
    }
    /// What the package's own bytes carry, as far as the scan has read it.
    pub fn facts(&self) -> PackageFacts {
        PackageFacts {
            chara_attr_data: self
                .structure
                .as_ref()
                .and_then(|structure| structure.face_data),
            particle_emitters: self
                .structure
                .as_ref()
                .map_or(0, |structure| structure.emitters()),
            named_by_item_table: self.named_by_item_table,
        }
    }
    pub fn confirmations(&self) -> Vec<Confirmation> {
        lycoris_formats::catalog::confirm(&self.classification, &self.facts())
    }
    pub fn has_conflict(&self) -> bool {
        self.confirmations()
            .iter()
            .any(|confirmation| confirmation.is_conflict())
    }
    pub fn label(&self) -> String {
        match &self.structure {
            Some(structure) => format!(
                "{}  ·  {}  ·  {} segments  ·  FPS {}  FSS {}  ·  {} bytes",
                self.name_label(),
                self.address,
                structure.segments,
                structure.count("FPS"),
                structure.count("FSS"),
                structure.decoded_bytes,
            ),
            None => format!(
                "{}  ·  {}  ·  {} stored bytes",
                self.name_label(),
                self.address,
                self.stored_bytes
            ),
        }
    }
}

/// The entity ids the shipped item-parameter table names as equipment models.
///
/// One small read; a source without the file simply loses that corroboration,
/// which is a fact about the source and never an error here.
fn equipment_models(source: &dyn AssetSource, limit: usize) -> BTreeSet<u32> {
    let disk = DiskIndex(lycoris_formats::catalog::PARAMETER_BASE + 5);
    let Ok(size) = source.size(disk) else {
        return BTreeSet::new();
    };
    if size == 0 || size as usize > limit {
        return BTreeSet::new();
    }
    let Ok(raw) = source.read_range(disk, 0, size) else {
        return BTreeSet::new();
    };
    let decoded = if raw.starts_with(b"SLZ") {
        let Ok(header) = lycoris_formats::slz::Header::parse(&raw) else {
            return BTreeSet::new();
        };
        let Some(payload) = 16usize
            .checked_add(header.compressed_size as usize)
            .and_then(|end| raw.get(16..end))
        else {
            return BTreeSet::new();
        };
        match lycoris_formats::slz::decode_payload(
            payload,
            header.mode,
            header.raw_size as usize,
            limit,
        ) {
            Ok(decoded) => decoded,
            Err(_) => return BTreeSet::new(),
        }
    } else {
        raw
    };
    match lycoris_formats::item_parameters::ItemParameters::parse(&decoded, decoded.len() / 28) {
        Ok(table) => lycoris_formats::catalog::equipment_model_ids(&table, ITEM_RECORD_LIMIT),
        Err(_) => BTreeSet::new(),
    }
}

/// Item-parameter records read before the walk stops.
const ITEM_RECORD_LIMIT: u32 = 65536;

fn entity_name(names: &lycoris_session_assets::item_names::GameNames, entity: u32) -> Option<&str> {
    names
        .character_name(entity)
        .or_else(|| names.enemy_name(entity))
}

/// Enumerate every kind-0 entity package the datacenter addresses.
///
/// Reads only the datacenter index and the item-parameter table, so the
/// browser is populated and categorised before any package is opened.
pub fn model_index(
    source: &dyn AssetSource,
    build: GameBuild,
    limit: usize,
) -> io::Result<Vec<ModelRow>> {
    let mut center = DataCenter::load(source, limit)?;
    let equipment = equipment_models(source, limit);
    // The game's own written names, from the roster tables it reads itself.
    // A source without them simply leaves every row with its number.
    let names = lycoris_session_assets::item_names::GameNames::load(source, build).ok();
    let mut rows = Vec::new();
    for entity in datacenter::entity_ids() {
        let Some(location) = datacenter::entity_lookup(entity) else {
            continue;
        };
        let size = match source.size(location.disk) {
            Ok(size) => size,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for region in center.regions(entity, size)?.into_iter().filter(|region| {
            // Kind 0 is the entity model region; other kinds are animation,
            // face and parameter data that the Models browser does not list.
            region.kind == 0
        }) {
            for entry in region.entries.into_iter().filter(|entry| entry.bytes != 0) {
                rows.try_reserve(1).map_err(io::Error::other)?;
                rows.push(ModelRow {
                    entity,
                    disk: location.disk.0,
                    slot: entry.slot,
                    address: format!("{}#0.{}/1~0", location.disk.0, entry.slot),
                    stored_bytes: entry.bytes,
                    classification: lycoris_formats::catalog::classify(location.disk, build),
                    named_by_item_table: equipment.contains(&entity),
                    name: names
                        .as_ref()
                        .and_then(|names| entity_name(names, entity))
                        .map(str::to_owned),
                    structure: None,
                    error: None,
                });
            }
        }
    }
    Ok(rows)
}

pub fn package_bytes(source: &dyn AssetSource, address: &str, limit: usize) -> io::Result<Vec<u8>> {
    vfs::Vfs::new(source, limit).read(&address.parse()?)
}

/// The stored entry a package address lives in: `1585#0.1/1~0` -> `1585#0.1`.
///
/// One entry holds both the CharaAttrData block (Kods slot 0) and the model
/// chain (Kods slot 1), so reading it once gives the browser both.
pub fn entry_of(address: &str) -> &str {
    address.split('/').next().unwrap_or(address)
}

/// Read one stored entity entry. This is the source-read half; the coordinator
/// owns it and performs no decoding.
pub fn entry_bytes(source: &dyn AssetSource, address: &str, limit: usize) -> io::Result<Vec<u8>> {
    vfs::Vfs::new(source, limit).read(&entry_of(address).parse()?)
}

/// One Kods slot of a stored entry, decompressed. `None` when the slot is
/// absent; a slot that is present but does not decode is an error.
fn entry_slot(entry: &[u8], slot: usize, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let Some(start) = Kods::parse(entry, 0)?.internal_address(slot)? else {
        return Ok(None);
    };
    let tail = entry
        .get(start..)
        .ok_or_else(|| io::Error::other("entry slot outside the stored entry"))?;
    Ok(lycoris_formats::slz::decode_chain(tail, limit, 1024)?
        .into_iter()
        .next())
}

/// The decoded halves of one stored entry.
pub struct EntryData {
    /// Kods slot 1: the model package the viewing area uploads.
    pub package: Vec<u8>,
    /// Kods slot 0, when it is a CharaAttrData block.
    pub attributes: Option<CharaAttrData>,
}

/// Decode one stored entry. This is the decode half; a worker owns it and it
/// never reads the source.
pub fn decode_entry(entry: &[u8], limit: usize) -> io::Result<EntryData> {
    let package = entry_slot(entry, 1, limit)?
        .ok_or_else(|| io::Error::other("entity entry has no model slot"))?;
    // An entry without a readable attribute block is a fact about the package,
    // not a failure of the scan: only characters carry face data in it.
    let attributes = entry_slot(entry, 0, limit)
        .ok()
        .flatten()
        .as_deref()
        .and_then(lycoris_formats::catalog::chara_attr_data);
    Ok(EntryData {
        package,
        attributes,
    })
}

pub fn structure(entry: &EntryData) -> io::Result<ModelStructure> {
    let data: &[u8] = &entry.package;
    let segments = chain::segments(data, SEGMENT_LIMIT)?;
    let mut tags: BTreeMap<String, usize> = BTreeMap::new();
    for segment in &segments {
        *tags.entry(tag_name(segment.magic)).or_insert(0) += 1;
    }
    Ok(ModelStructure {
        decoded_bytes: data.len(),
        segments: segments.len(),
        tags,
        face_data: entry.attributes,
    })
}

/// `b"FPS\0"` -> `"FPS"`. Non-printable bytes become `.` so an unknown tag is
/// still shown rather than dropped.
pub fn tag_name(magic: [u8; 4]) -> String {
    magic
        .iter()
        .filter(|byte| **byte != 0)
        .map(|byte| {
            if byte.is_ascii_graphic() {
                char::from(*byte)
            } else {
                '.'
            }
        })
        .collect()
}

/// Structural detail for the inspector. Read-only: nothing here poses,
/// animates or edits the package.
#[derive(Debug, Clone, Default)]
pub struct ModelDetail {
    pub address: String,
    pub decoded_bytes: usize,
    pub segments: Vec<SegmentFacts>,
    pub fps_records: usize,
    pub fps_triangle_strips: usize,
    pub texture_entries: usize,
    pub fis_images: usize,
    pub named_texture_references: usize,
    pub unsupported_texture_references: usize,
    pub fss_nodes: usize,
    pub modifier_nodes: BTreeMap<&'static str, usize>,
    pub physique: Vec<PhysiqueFacts>,
    pub animation: Option<AnimationFacts>,
    /// `LCTP` emitter segments in this package.
    pub emitters: usize,
    /// The CharaAttrData header of this entry's Kods slot 0, when it has one.
    pub face_data: Option<CharaAttrData>,
    /// Readers that refused. Shown verbatim; never silently dropped.
    pub problems: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SegmentFacts {
    pub index: usize,
    pub tag: String,
    pub offset: usize,
    pub bytes: usize,
}

#[derive(Debug, Clone)]
pub struct PhysiqueFacts {
    pub segment: usize,
    pub blocks: usize,
    pub bones: usize,
    pub double_buffered: bool,
}

#[derive(Debug, Clone)]
pub struct AnimationFacts {
    pub tracks: usize,
    pub controllers: usize,
    pub channels: usize,
    pub duration_frames: f32,
    pub last_key_frame: f32,
    pub version: u32,
}

fn modifier_label(node_type: u8) -> Option<&'static str> {
    match node_type {
        physique::NODE_PHYSIQUE => Some("physique"),
        physique::NODE_MORPH => Some("morph"),
        physique::NODE_REFLECT => Some("reflect"),
        physique::NODE_RGBA => Some("rgba"),
        _ => None,
    }
}

/// Collect the structural facts the inspector shows for one package.
///
/// Each reader is run inside its own fallible block so one refusal names its
/// segment instead of blanking the whole inspector.
pub fn detail(address: &str, entry: &EntryData) -> io::Result<ModelDetail> {
    let data: &[u8] = &entry.package;
    let segments = chain::segments(data, SEGMENT_LIMIT)?;
    let mut detail = ModelDetail {
        address: address.to_owned(),
        decoded_bytes: data.len(),
        face_data: entry.attributes,
        emitters: segments
            .iter()
            .filter(|segment| segment.magic == lycoris_formats::fisp::EMITTER_MAGIC)
            .count(),
        ..Default::default()
    };
    for (index, segment) in segments.iter().enumerate() {
        detail.segments.try_reserve(1).map_err(io::Error::other)?;
        detail.segments.push(SegmentFacts {
            index,
            tag: tag_name(segment.magic),
            offset: segment.offset,
            bytes: segment.data.len(),
        });
        if &segment.magic == b"FPS\0" {
            match fps::records(segment, SEGMENT_LIMIT) {
                Ok(records) => {
                    detail.fps_records += records.len();
                    detail.fps_triangle_strips += records
                        .iter()
                        .filter(|record| record.packets[4].is_some())
                        .count();
                }
                Err(error) => detail
                    .problems
                    .push(format!("FPS segment {index}: {error}")),
            }
            match texture::entries(data, segment, SEGMENT_LIMIT) {
                Ok(entries) => {
                    detail.texture_entries += entries.len();
                    for entry in &entries {
                        match entry.image {
                            texture::ImageReference::ClutHeader { .. } => detail.fis_images += 1,
                            texture::ImageReference::Named(_) => {
                                detail.named_texture_references += 1
                            }
                            texture::ImageReference::Unsupported { .. } => {
                                detail.unsupported_texture_references += 1
                            }
                        }
                    }
                }
                Err(error) => detail
                    .problems
                    .push(format!("texture table of segment {index}: {error}")),
            }
        }
        if &segment.magic == b"FSS\0" {
            match ssf::parse(segment, NODE_LIMIT, NODE_LIMIT) {
                Ok(tree) => {
                    detail.fss_nodes += tree.nodes.len();
                    for node in &tree.nodes {
                        if let Some(label) = modifier_label(node.node_type()) {
                            *detail.modifier_nodes.entry(label).or_insert(0) += 1;
                        }
                    }
                }
                Err(error) => detail
                    .problems
                    .push(format!("FSS segment {index}: {error}")),
            }
        }
        if &segment.magic == b"IDOM" {
            match physique::parse_header(segment, NODE_LIMIT, NODE_LIMIT) {
                Ok(header) => {
                    detail.physique.try_reserve(1).map_err(io::Error::other)?;
                    detail.physique.push(PhysiqueFacts {
                        segment: index,
                        blocks: header.block_count,
                        bones: header.bone_nodes.len(),
                        double_buffered: header.double_buffered,
                    });
                }
                Err(error) => detail
                    .problems
                    .push(format!("physique segment {index}: {error}")),
            }
        }
    }
    if let Some(header) = fas::find_header(&segments) {
        match fas::parse_with_header(data, header, fas::Limits::default()) {
            Ok(animation) => {
                detail.animation = Some(AnimationFacts {
                    tracks: animation.tracks.len(),
                    controllers: animation.controller_count as usize,
                    channels: animation.channel_count(),
                    duration_frames: animation.duration,
                    last_key_frame: animation.last_key_frame(),
                    version: animation.version,
                })
            }
            Err(error) => detail.problems.push(format!("HFAS: {error}")),
        }
    }
    Ok(detail)
}

/// The five map slot formats the browser reports presence for.
pub const NAMED_MAP_FORMATS: [&str; 5] = ["RLF2", "TGIL", "DNAL", "RTA", "SEQW"];

/// One map archive: disk file index minus 206 is its map id.
#[derive(Debug, Clone)]
pub struct MapRow {
    pub map: u32,
    pub disk: u32,
    pub stored_bytes: u64,
    /// Slot 1..=9 offsets from the archive header, before any decoding.
    pub present_slots: [bool; 9],
    /// Filled by the slot scan.
    pub slots: Option<Vec<SlotFacts>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SlotFacts {
    pub slot: usize,
    pub decoded_bytes: usize,
    /// Named formats recognised in this slot, from magics only.
    pub formats: Vec<String>,
    pub note: Option<String>,
}

impl MapRow {
    /// The engine's own classification of this disk file. A map row is a map
    /// because `GetMapFileNumber` reaches its file number, not because it was
    /// enumerated here; `classify` is asked so the browser shows the same
    /// evidence string the Models browser does.
    #[must_use]
    pub fn classification(&self) -> Classification {
        lycoris_formats::catalog::classify(DiskIndex(self.disk), GameBuild::Unknown)
    }
    /// `Map 6`, the category and the id inside it.
    #[must_use]
    pub fn category_label(&self) -> String {
        let classification = self.classification();
        match classification.id_in_category {
            Some(id) => format!("{} {id}", classification.category.singular()),
            None => classification.category.label().to_owned(),
        }
    }
    /// Which of `NAMED_MAP_FORMATS` this archive was found to contain.
    pub fn named_formats(&self) -> Vec<&'static str> {
        let Some(slots) = &self.slots else {
            return Vec::new();
        };
        NAMED_MAP_FORMATS
            .into_iter()
            .filter(|name| {
                slots
                    .iter()
                    .any(|slot| slot.formats.iter().any(|found| found == name))
            })
            .collect()
    }
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_ascii_lowercase();
        if query.is_empty() {
            return true;
        }
        query.split_whitespace().all(|term| {
            if let Some(name) = NAMED_MAP_FORMATS
                .into_iter()
                .find(|name| name.eq_ignore_ascii_case(term))
            {
                return self.named_formats().contains(&name);
            }
            self.map.to_string().contains(term) || self.disk.to_string().contains(term)
        })
    }
    pub fn label(&self) -> String {
        match &self.slots {
            Some(slots) => format!(
                "map {}  ·  disk {}  ·  {} slots  ·  {}",
                self.map,
                self.disk,
                slots.len(),
                if self.named_formats().is_empty() {
                    "no named format".to_owned()
                } else {
                    self.named_formats().join(" ")
                }
            ),
            None => format!(
                "map {}  ·  disk {}  ·  {} slots present  ·  {} bytes",
                self.map,
                self.disk,
                self.present_slots.iter().filter(|slot| **slot).count(),
                self.stored_bytes
            ),
        }
    }
}

/// Enumerate every map archive on the source. `map_file` is the engine's own
/// `GetMapFileNumber` rule, so the id/disk relation is not re-derived here.
pub fn map_index(source: &dyn AssetSource) -> io::Result<Vec<MapRow>> {
    let mut rows = Vec::new();
    for map in 0..1000u32 {
        let Some(file) = datacenter::map_file(source, map)? else {
            continue;
        };
        rows.try_reserve(1).map_err(io::Error::other)?;
        rows.push(MapRow {
            map,
            disk: file.disk.0,
            stored_bytes: file.bytes,
            present_slots: [false; 9],
            slots: None,
            error: None,
        });
    }
    Ok(rows)
}

/// Read one map archive. This is the source-read half; it performs no
/// decoding, so the loading coordinator owns it.
pub fn map_archive(
    source: &dyn AssetSource,
    map: u32,
    limit: usize,
) -> io::Result<lycoris_assets::map_archive::PreparedMapArchive> {
    lycoris_assets::map_archive::PreparedMapArchive::load(source, map, limit)?
        .ok_or_else(|| io::Error::other("map archive vanished after enumeration"))
}

/// Report each attachment slot's decoded formats. This is the decode half; it
/// never reads the source, so a decoding worker owns it.
pub fn map_slots_of(
    archive: &lycoris_assets::map_archive::PreparedMapArchive,
    limit: usize,
) -> io::Result<([bool; 9], Vec<SlotFacts>)> {
    let present = archive.attachments().map(|slot| slot.is_some());
    let mut facts = Vec::new();
    for slot in 1..=9usize {
        if !present[slot - 1] {
            continue;
        }
        facts.try_reserve(1).map_err(io::Error::other)?;
        match archive.decode_attachment(slot, limit) {
            Ok(Some(bytes)) => {
                let (formats, note) = detect_formats(&bytes);
                facts.push(SlotFacts {
                    slot,
                    decoded_bytes: bytes.len(),
                    formats,
                    note,
                });
            }
            Ok(None) => {}
            Err(error) => facts.push(SlotFacts {
                slot,
                decoded_bytes: 0,
                formats: Vec::new(),
                note: Some(error.to_string()),
            }),
        }
    }
    Ok((present, facts))
}

/// Prepare the explicit static volume integration for one map archive and one
/// hand-chosen FSS attachment of one model package.
///
/// This is the same preparation `--volume-preview` runs headlessly: map slot 3
/// is the scene chain and slot 5 the terrain, exactly the `<map>/3~0` and
/// `<map>/5~0` addresses that command takes. Nothing about the pairing is
/// inferred; the caller chooses both sides.
pub fn volume_preview(
    model: &[u8],
    archive: &lycoris_assets::map_archive::PreparedMapArchive,
    tree_segment: usize,
    node: usize,
    limit: usize,
) -> io::Result<Vec<lycoris_assets::terrain_shadow::PreparedVolumeDraw>> {
    let scene = archive
        .decode_attachment(3, limit)?
        .ok_or_else(|| io::Error::other("map archive has no slot 3 scene chain"))?;
    let terrain = archive
        .decode_attachment(5, limit)?
        .ok_or_else(|| io::Error::other("map archive has no slot 5 terrain"))?;
    crate::static_shadow_preview::prepare(
        model,
        &scene,
        &terrain,
        lycoris_assets::assembly::AttachmentSource { tree_segment, node },
        [0.; 3],
        None,
    )
}

/// Whole-slot containers that are not 16-byte segment chains, keyed by their
/// own leading magic. `RTA\0` in particular cannot be walked as a chain: a
/// shipped collision segment's size word runs past its own buffer, which
/// `map-record-check` already handles with a dedicated reader.
const SLOT_CONTAINERS: [(&[u8; 4], &str); 6] = [
    (b"RLF2", "RLF2"),
    (b"SEQW", "SEQW"),
    (b"RTA\0", "RTA"),
    (b"RMF1", "RMF1"),
    (b"RBAD", "RBAD"),
    (b"Kods", "Kods"),
];

/// Recognise a decoded slot from its own magics. A slot whose leading bytes
/// name a whole-slot container is reported by that name; otherwise the 16-byte
/// segment chain is walked and its tags collected. Nothing is inferred from a
/// slot index, and a slot that matches neither is reported as unrecognised
/// with its leading bytes rather than guessed at.
pub fn detect_formats(bytes: &[u8]) -> (Vec<String>, Option<String>) {
    let leading: Option<&[u8]> = bytes.get(..4);
    for (magic, name) in SLOT_CONTAINERS {
        if leading == Some(magic.as_slice()) {
            return (vec![(*name).to_owned()], None);
        }
    }
    let mut formats = Vec::new();
    match chain::segments(bytes, SEGMENT_LIMIT) {
        Ok(segments) => {
            for segment in &segments {
                let tag = tag_name(segment.magic);
                if !formats.contains(&tag) {
                    formats.push(tag);
                }
            }
            (formats, None)
        }
        Err(error) => (
            formats,
            Some(format!(
                "no recognised container; leading bytes {:02X?}: {error}",
                leading.unwrap_or(&[])
            )),
        ),
    }
}

#[cfg(test)]
#[path = "../tests/unit/catalog/tests.rs"]
mod tests;
