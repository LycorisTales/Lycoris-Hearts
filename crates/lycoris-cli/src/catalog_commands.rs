use lycoris_core::DiskIndex;
use lycoris_formats::{
    catalog::{self, Category, PackageFacts},
    datacenter::DataCenter,
    item_parameters::ItemParameters,
    slz,
    source::{DEFAULT_READ_LIMIT, open_source},
    vfs,
};
use std::{collections::BTreeMap, error::Error, path::Path};

/// Chain traversal budget. A package needing more is a finding, not a reason to
/// widen this.
const SEGMENT_LIMIT: usize = 65536;
/// Item-parameter records read before the walk stops. The shipped table is far
/// smaller; this only bounds a damaged one.
const ITEM_RECORD_LIMIT: u32 = 65536;
/// Failure rows kept verbatim. The count is always exact.
const FAILURE_ROWS: usize = 200;

const ITEM_PARAMETER_KIND: u32 = 5;

/// Presentation labels imported from a community identifier table.
/// Used for cross-checking, never to decide a category.
mod label_table {
    pub const FIRST_INDEX: u32 = 207;
    pub const LAST_INDEX: u32 = 2423;
    /// `MAPS` is `disk -> (id, name)` with `id = disk - 206`.
    pub const MAP_FIRST: u32 = 207;
    pub const MAP_LAST: u32 = 1205;
    pub const MAP_BASE: u32 = 206;

    pub const CHARACTER_FIRST: u32 = 1207;
    /// `OTHER` covers the files the sheet names without an id: the object and
    /// effect archives.
    pub const NOTE: &str = "community spreadsheet via iso_labels.py; legacy-derived, provenance \
                            open; cross-check only, never ground truth";
}

#[derive(Default)]
struct GroupTally {
    files_present: u64,
    files_absent: u64,
    packages: u64,
    face_data: u64,
    emitter_packages: u64,
    emitters: u64,
    item_table_named: u64,
    confirmed: u64,
    conflicts: u64,
}

#[derive(Default)]
struct Report {
    failure_count: u64,
    failures: Vec<serde_json::Value>,
    conflicts: Vec<serde_json::Value>,
    /// Per category: files present on the source.
    category_files: BTreeMap<Category, u64>,
    /// Per category: non-empty kind-0 packages inside those files.
    category_packages: BTreeMap<Category, u64>,
    /// Per entity group.
    groups: BTreeMap<usize, GroupTally>,
    /// Entity ids the item table names that no group accepts.
    item_ids_outside_groups: Vec<u32>,
    item_records: u64,
    item_model_ids: u64,
}

impl Report {
    fn fail(&mut self, address: &str, message: String) {
        self.failure_count += 1;
        if self.failures.len() < FAILURE_ROWS {
            self.failures
                .push(serde_json::json!({"address": address, "error": message}));
        }
    }
}

/// Read the item-parameter table, when the source carries one.
fn item_parameter_bytes(source: &dyn lycoris_formats::source::AssetSource) -> Option<Vec<u8>> {
    let disk = DiskIndex(catalog::PARAMETER_BASE + ITEM_PARAMETER_KIND);
    let size = source.size(disk).ok()?;
    if size == 0 || size > DEFAULT_READ_LIMIT {
        return None;
    }
    let raw = source.read_range(disk, 0, size).ok()?;
    if !raw.starts_with(b"SLZ") {
        return Some(raw);
    }
    let header = slz::Header::parse(&raw).ok()?;
    let end = 16usize.checked_add(header.compressed_size as usize)?;
    let payload = raw.get(16..end)?;
    slz::decode_payload(
        payload,
        header.mode,
        header.raw_size as usize,
        DEFAULT_READ_LIMIT as usize,
    )
    .ok()
}

pub fn check(game_path: &Path, output: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let source = source.as_ref();
    let revision = source.revision()?;
    let identity = lycoris_formats::build::identify(source)?;
    let build = identity.build;
    let bands = catalog::bands(build);

    let item_bytes = item_parameter_bytes(source);
    let mut equipment_models = std::collections::BTreeSet::new();
    let mut report = Report::default();
    if let Some(bytes) = &item_bytes {
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        report.item_records = (bytes.len() / 28) as u64;
        equipment_models = catalog::equipment_model_ids(&table, ITEM_RECORD_LIMIT);
        report.item_model_ids = equipment_models.len() as u64;
        report.item_ids_outside_groups = equipment_models
            .iter()
            .copied()
            .filter(|id| {
                !bands
                    .iter()
                    .any(|band| (band.first_id..=band.last_id).contains(id))
            })
            .collect();
    }

    // Every file number the loaders address, present on this source or not.
    let present: std::collections::BTreeSet<u32> =
        source.indices().into_iter().map(|index| index.0).collect();
    let highest = present.iter().copied().max().unwrap_or(0);
    for disk in 0..=highest {
        let classification = catalog::classify(DiskIndex(disk), build);
        if present.contains(&disk) {
            *report
                .category_files
                .entry(classification.category)
                .or_default() += 1;
        }
        if let Some(band) = bands.iter().find(|band| band.contains_disk(disk)) {
            let tally = report.groups.entry(band.group).or_default();
            if present.contains(&disk) {
                tally.files_present += 1;
            } else {
                tally.files_absent += 1;
            }
        }
    }

    let mut center = DataCenter::load(source, DEFAULT_READ_LIMIT as usize)?;
    let mut reader = vfs::Vfs::new(source, DEFAULT_READ_LIMIT as usize);
    let mut scanned = 0u64;
    for band in bands {
        for id in band.first_id..=band.last_id {
            let disk = DiskIndex(band.base + id - band.bias);
            let size = match source.size(disk) {
                Ok(size) => size,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    report.fail(&disk.0.to_string(), error.to_string());
                    continue;
                }
            };
            if size == 0 {
                continue;
            }
            let regions = match center.regions(id, size) {
                Ok(regions) => regions,
                Err(error) => {
                    report.fail(&disk.0.to_string(), error.to_string());
                    continue;
                }
            };
            let classification = catalog::classify(disk, build);
            for region in regions.into_iter().filter(|region| region.kind == 0) {
                for entry in region.entries.into_iter().filter(|entry| entry.bytes != 0) {
                    let base = format!("{}#0.{}", disk.0, entry.slot);
                    let mut facts = PackageFacts {
                        named_by_item_table: equipment_models.contains(&id),
                        ..PackageFacts::default()
                    };
                    // Kods slot 0 of the modelling entry: absent or not a
                    // CharaAttrData block is a fact, never a failure.
                    if let Ok(address) = format!("{base}/0~0").parse()
                        && let Ok(block) = reader.read(&address)
                    {
                        facts.chara_attr_data = catalog::chara_attr_data(&block);
                    }
                    let model = format!("{base}/1~0");
                    match model
                        .parse()
                        .map_err(std::io::Error::other)
                        .and_then(|address| reader.read(&address))
                    {
                        Ok(package) => match catalog::particle_emitters(&package, SEGMENT_LIMIT) {
                            Ok(count) => facts.particle_emitters = count,
                            Err(error) => report.fail(&model, error.to_string()),
                        },
                        Err(error) => report.fail(&model, error.to_string()),
                    }
                    let confirmations = catalog::confirm(&classification, &facts);
                    *report
                        .category_packages
                        .entry(classification.category)
                        .or_default() += 1;
                    let tally = report.groups.entry(band.group).or_default();
                    tally.packages += 1;
                    if facts
                        .chara_attr_data
                        .is_some_and(|attributes| attributes.is_face())
                    {
                        tally.face_data += 1;
                    }
                    if facts.particle_emitters != 0 {
                        tally.emitter_packages += 1;
                        tally.emitters += facts.particle_emitters as u64;
                    }
                    if facts.named_by_item_table {
                        tally.item_table_named += 1;
                    }
                    if confirmations.iter().any(|found| found.agrees) {
                        tally.confirmed += 1;
                    }
                    for conflict in confirmations.iter().filter(|found| found.is_conflict()) {
                        report.groups.entry(band.group).or_default().conflicts += 1;
                        if report.conflicts.len() < FAILURE_ROWS {
                            report.conflicts.push(serde_json::json!({
                                "address": model, "entity": id,
                                "file_number_says": classification.category,
                                "structure_proves": conflict.proves,
                                "proof": conflict.proof, "evidence": conflict.evidence}));
                        }
                    }
                    scanned += 1;
                    if scanned.is_multiple_of(200) {
                        eprintln!("Classified {scanned} entity packages; Ctrl+C cancels");
                    }
                }
            }
        }
    }
    source.validate_revision(&revision)?;

    let formulas: Vec<_> = std::iter::once(serde_json::json!({
        "category": Category::Map, "rule": "disk = map + 206, map < 1000",
        "first_disk": catalog::MAP_BASE,
        "last_disk": catalog::MAP_BASE + catalog::MAP_ID_LIMIT - 1,
        "evidence": catalog::classify(DiskIndex(catalog::MAP_BASE), build).evidence}))
    .chain(bands.iter().map(|band| {
        serde_json::json!({
            "category": band.category, "group": band.group,
            "rule": format!("disk = {} + (id - {}), id {}..={}",
                band.base, band.bias, band.first_id, band.last_id),
            "first_disk": band.first_disk(), "last_disk": band.last_disk(),
            "evidence": band.evidence})
    }))
    .collect();

    let groups: Vec<_> = bands
        .iter()
        .map(|band| {
            let tally = report.groups.get(&band.group);
            serde_json::json!({
                "group": band.group, "category": band.category,
                "disks": [band.first_disk(), band.last_disk()],
                "ids": [band.first_id, band.last_id],
                "files_present": tally.map_or(0, |t| t.files_present),
                "files_absent": tally.map_or(0, |t| t.files_absent),
                "packages": tally.map_or(0, |t| t.packages),
                "face_data": tally.map_or(0, |t| t.face_data),
                "emitter_packages": tally.map_or(0, |t| t.emitter_packages),
                "emitters": tally.map_or(0, |t| t.emitters),
                "item_table_named": tally.map_or(0, |t| t.item_table_named),
                "structurally_confirmed": tally.map_or(0, |t| t.confirmed),
                "conflicts": tally.map_or(0, |t| t.conflicts)})
        })
        .collect();

    let map_band = serde_json::json!({
        "formula_first_disk": catalog::MAP_BASE, "formula_last_disk":
            catalog::MAP_BASE + catalog::MAP_ID_LIMIT - 1,
        "label_first_disk": label_table::MAP_FIRST, "label_last_disk": label_table::MAP_LAST,
        "label_id_rule": format!("id = disk - {}", label_table::MAP_BASE),
        "same_id_rule": label_table::MAP_BASE == catalog::MAP_BASE,
        "formula_files_the_label_table_omits":
            (catalog::MAP_BASE..label_table::MAP_FIRST).collect::<Vec<_>>()});
    let character_band = serde_json::json!({
        "formula_first_disk": bands[0].first_disk(),
        "label_first_disk": label_table::CHARACTER_FIRST,
        "agrees": bands[0].first_disk() == label_table::CHARACTER_FIRST});
    let entity_band = serde_json::json!({
        "formula_last_disk": bands[4].last_disk(), "label_last_index": label_table::LAST_INDEX,
        "formula_files_beyond_the_label_band":
            (label_table::LAST_INDEX + 1..=bands[4].last_disk()).collect::<Vec<_>>(),
        "label_first_index": label_table::FIRST_INDEX,
        "group_bases_absent_from_both": bands.iter().map(|band| band.base).collect::<Vec<_>>()});

    let json = serde_json::json!({
        "build": identity,
        "evidence_class": "engine_formula_disk_categories",
        "source": game_path.display().to_string(),
        "profile": "file numbers from loader formulas only; structure from package bytes only; \
                    no name, no label table, no heuristic",
        "formulas": formulas,
        "category_files": report.category_files.iter()
            .map(|(category, count)| (category.label(), *count)).collect::<BTreeMap<_, _>>(),
        "category_packages": report.category_packages.iter()
            .map(|(category, count)| (category.label(), *count)).collect::<BTreeMap<_, _>>(),
        "groups": groups,
        "item_parameter_table": {
            "disk": catalog::PARAMETER_BASE + ITEM_PARAMETER_KIND, "records": report.item_records,
            "distinct_model_ids": report.item_model_ids,
            "model_ids_no_group_accepts": report.item_ids_outside_groups},
        "label_table_cross_check": {
            "provenance": label_table::NOTE, "maps": map_band,
            "characters": character_band, "entity_band": entity_band},
        "conflicts": report.conflicts,
        "failures": report.failures,
        "failure_count": report.failure_count});

    match output {
        Some(path) => {
            std::fs::write(path, serde_json::to_string_pretty(&json)?)?;
            eprintln!("Wrote {}", path.display());
        }
        None => println!("{}", serde_json::to_string_pretty(&json)?),
    }
    if report.failure_count != 0 {
        return Err("catalog corpus contains failures; see the JSON report".into());
    }
    Ok(())
}
