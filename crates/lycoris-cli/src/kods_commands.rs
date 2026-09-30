use lycoris_core::DiskIndex;
use lycoris_formats::{
    catalog,
    datacenter::{self, DataCenter},
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::path::Path;

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

fn walk(center: &mut DataCenter, entity: u32, file_bytes: u64) -> serde_json::Value {
    match center.regions(entity, file_bytes) {
        Ok(regions) => {
            let tiled = regions
                .iter()
                .map(|region| region.offset + region.bytes)
                .max();
            serde_json::json!({
                "status": "parsed",
                "kinds": regions.len(),
                "tiled_bytes": tiled,
                "tiles_the_file": tiled == Some(file_bytes),
                "kind0_entries": regions
                    .iter()
                    .find(|region| region.kind == 0)
                    .map(|region| region.entries.len()),
                "kind0_first_non_empty_slot": regions
                    .iter()
                    .find(|region| region.kind == 0)
                    .and_then(|region| region.entries.iter().find(|e| e.bytes != 0))
                    .map(|entry| entry.slot),
            })
        }
        Err(error) => serde_json::json!({"status": "error", "error": error.to_string()}),
    }
}

/// Probe each `disk` with both candidate datacenter keys.
pub fn span_probe(game_path: &Path, disks: &[u32]) -> Fallible<()> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let mut center = DataCenter::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    let mut rows = Vec::new();
    for &disk in disks {
        let index = DiskIndex(disk);
        let file_bytes = source.size(index)?;
        let classification = catalog::classify(index, build.build);
        let relative = classification.id_in_category;
        let global = datacenter::entity_for_disk(index);
        rows.push(serde_json::json!({
            "disk": disk,
            "file_bytes": file_bytes,
            "category": format!("{:?}", classification.category),
            "group_relative_key": relative,
            "global_entity_key": global,
            "keys_coincide": relative == global,
            "global_entity_archive": global
                .and_then(datacenter::entity_lookup)
                .map(|location| location.disk.0),
            "by_global_entity": global.map(|entity| walk(&mut center, entity, file_bytes)),
            "by_group_relative_index": relative.map(|entity| walk(&mut center, entity, file_bytes)),
        }));
    }
    source.validate_revision(&revision)?;
    println!(
        "{}",
        serde_json::json!({
            "build": build,
            "evidence_class": "datacenter_key_attribution",
            "note": "entity file lookup; load data index puts five group tables in Kods slots 2..6 of disk 5, so only the global entity id names a group. The nine kind regions tile the archive exactly.",
            "disks": rows,
        })
    );
    Ok(())
}
