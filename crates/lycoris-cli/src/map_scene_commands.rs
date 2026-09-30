//! Whole-corpus static map-scene preparation.
//!
//! Builds every map archive's static scene with `lycoris_render::map_scene` and
//! reports what each one produced: paint-list items, nodes hidden at spawn and
//! by the entry script, terrain groups and their attachments, DNAL height
//! grids, authored lights and the world-clock band an explicit day frame
//! selects. No GPU, no window, no hierarchy evaluation.
//!
//! A map that cannot be prepared is a **failure row**, named with its stage and
//! error, and the command exits non-zero. It is never dropped from the totals.
use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
use lycoris_render::map_scene::{self, MapSceneOptions};
use serde_json::{Value, json};
use std::{collections::BTreeMap, error::Error, fs, path::Path};

/// Reasons kept verbatim per map; the counts are always exact.
const REASON_LIMIT: usize = 6;

fn count(counts: &mut BTreeMap<String, usize>, key: &str) {
    *counts.entry(key.to_string()).or_insert(0) += 1;
}

pub fn map_scene_check(
    game_path: &Path,
    day_frame: f64,
    output: Option<&Path>,
) -> Result<(), Box<dyn Error>> {
    if !day_frame.is_finite() {
        return Err("--day-frame must be a finite 0..120 day-clock frame".into());
    }
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let options = MapSceneOptions {
        day_frame,
        ..MapSceneOptions::default()
    };

    let (mut archives, mut prepared, mut failures) = (0usize, 0usize, 0usize);
    let mut totals = map_scene::MapSceneReport::default();
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut maps_with_schedule = 0usize;
    let mut rows = Vec::new();

    for map in 0..1000u32 {
        let Some(file) = lycoris_formats::datacenter::map_file(source.as_ref(), map)? else {
            continue;
        };
        archives += 1;
        let built = (|| -> std::io::Result<map_scene::MapScene> {
            let archive =
                lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)?
                    .ok_or_else(|| {
                        std::io::Error::other("map archive vanished after enumeration")
                    })?;
            map_scene::prepare_archive(&archive, limit, &options)
        })();
        let scene = match built {
            Ok(scene) => scene,
            Err(error) => {
                failures += 1;
                rows.push(json!({
                    "map": map,
                    "disk": file.disk.0,
                    "status": "error",
                    "error": error.to_string(),
                }));
                continue;
            }
        };
        prepared += 1;
        let report = &scene.report;
        totals.trees += report.trees;
        totals.objects_placed += report.objects_placed;
        totals.nodes_placed += report.nodes_placed;
        totals.hidden_at_spawn += report.hidden_at_spawn;
        totals.hidden_by_script += report.hidden_by_script;
        totals.terrain_groups += report.terrain_groups;
        totals.terrain_groups_selected += report.terrain_groups_selected;
        totals.terrain_triangles += report.terrain_triangles;
        totals.terrain_attached += report.terrain_attached;
        totals.height_grids += report.height_grids;
        totals.height_samples += report.height_samples;
        totals.lights += report.lights;
        totals.shadow_lights += report.shadow_lights;
        totals.schedules += report.schedules;
        totals.schedule_bands += report.schedule_bands;
        maps_with_schedule += usize::from(report.schedules != 0);
        for entry in &report.unsupported {
            count(&mut reasons, &format!("{}: {}", entry.stage, entry.reason));
        }
        rows.push(json!({
            "map": map,
            "disk": file.disk.0,
            "status": "prepared",
            "trees": report.trees,
            "objects_placed": report.objects_placed,
            "nodes_placed": report.nodes_placed,
            "hidden_at_spawn": report.hidden_at_spawn,
            "hidden_by_script": report.hidden_by_script,
            "terrain_groups": report.terrain_groups,
            "terrain_groups_selected": report.terrain_groups_selected,
            "terrain_triangles": report.terrain_triangles,
            "terrain_attached": report.terrain_attached,
            "height_grids": report.height_grids,
            "height_samples": report.height_samples,
            "lights": report.lights,
            "shadow_lights": report.shadow_lights,
            "schedules": report.schedules,
            "schedule_bands": report.schedule_bands,
            "selected_band_second": report.selected_band_second,
            "unsupported": report.unsupported.len(),
            "unsupported_reasons": report
                .unsupported
                .iter()
                .take(REASON_LIMIT)
                .map(|entry| json!({
                    "stage": entry.stage,
                    "tree": entry.tree,
                    "node": entry.node,
                    "reason": entry.reason,
                }))
                .collect::<Vec<_>>(),
        }));
        if archives.is_multiple_of(100) {
            eprintln!("Prepared {archives} map archives; Ctrl+C cancels");
        }
    }
    source.validate_revision(&revision)?;

    let unsupported_total: usize = reasons.values().sum();
    let document = json!({
        "check": "map-scene-check",
        "evidence_class": "corpus_structure_validation",
        "source": {
            "path": game_path.display().to_string(),
            "build": format!("{:?}", build.build),
            "product_code": build.product_code,
            "save_namespace": build.save_namespace,
        },
        // Every switch that changes which records, groups or lights exist.
        "configuration": {
            "zone": options.zone,
            "day_frame": options.day_frame,
            "script_visibility": format!("{:?}", options.script_visibility),
            "groups": options
                .groups
                .selected()
                .iter()
                .map(|kind| kind.name())
                .collect::<Vec<_>>(),
            "rs_background": options.background.rgb,
            "include_shadow": options.build.include_shadow,
            "include_effects": options.build.include_effects,
            "specified_camera": options.build.specified_camera,
            "extend_transparent": options.build.extend_transparent,
            "sphere": format!("{:?}", options.build.sphere),
            "unnamed_alpha": format!("{:?}", options.build.unnamed_alpha),
            "pose": "stored; no animation sampled",
            "slots": "block 0 of slots 2, 3 and 5 only",
        },
        "totals": {
            "archives": archives,
            "prepared": prepared,
            "failures": failures,
            "trees": totals.trees,
            "objects_placed": totals.objects_placed,
            "nodes_placed": totals.nodes_placed,
            "hidden_at_spawn": totals.hidden_at_spawn,
            "hidden_by_script": totals.hidden_by_script,
            "terrain_groups": totals.terrain_groups,
            "terrain_groups_selected": totals.terrain_groups_selected,
            "terrain_triangles": totals.terrain_triangles,
            "terrain_attached": totals.terrain_attached,
            "height_grids": totals.height_grids,
            "height_samples": totals.height_samples,
            "lights": totals.lights,
            "shadow_lights": totals.shadow_lights,
            "maps_with_day_schedule": maps_with_schedule,
            "schedules": totals.schedules,
            "schedule_bands": totals.schedule_bands,
            "unsupported": unsupported_total,
        },
        "unsupported_reasons": Value::Object(
            reasons
                .iter()
                .map(|(reason, count)| (reason.clone(), json!(count)))
                .collect(),
        ),
        "maps": rows,
    });
    let text = serde_json::to_string_pretty(&document)?;
    match output {
        Some(path) => {
            if path.exists() {
                return Err(format!("{} already exists", path.display()).into());
            }
            fs::write(path, text)?;
            println!("wrote {}", path.display());
        }
        None => println!("{text}"),
    }
    println!(
        "maps {prepared}/{archives} prepared, {failures} failed; items {}, hidden {}, terrain \
         groups {} ({} attached), lights {}, day bands {}",
        totals.objects_placed,
        totals.hidden_at_spawn + totals.hidden_by_script,
        totals.terrain_groups,
        totals.terrain_attached,
        totals.lights,
        totals.schedule_bands,
    );
    if failures != 0 {
        return Err("map scene corpus contains failures; see JSON report".into());
    }
    Ok(())
}
