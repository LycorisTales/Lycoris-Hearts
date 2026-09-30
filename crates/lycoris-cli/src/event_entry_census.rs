//! Read-only census of every event entry's authored map-display path.
//!
//! This is deliberately narrower than playback: it opens the two event tables,
//! hashes each EVD payload, and applies `trigger_entry`'s static command walk.
//! It also reads the two NPC schedule lists whose launch maps the checked-in
//! event-chain summaries could not name.

use crate::event_commands::EventFiles;
use lycoris_core::sha256::Sha256;
use lycoris_formats::{
    evd::{ENTRY_OFFSET, Script},
    schedule::ScheduleData,
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::{collections::BTreeSet, io, path::Path};

const DECODE_LIMIT: usize = 16 * 1024 * 1024;
const MARKER_LIMIT: usize = 4096;
type MapSource = (Option<u32>, Option<bool>, usize);

fn marker_table_offset(parsed: &lycoris_formats::evd::ScriptSlice<'_>) -> Option<usize> {
    usize::try_from(parsed.markers.table_word_offset)
        .ok()
        .and_then(|words| words.checked_mul(4))
        .filter(|offset| *offset >= ENTRY_OFFSET && *offset <= parsed.script.payload().len())
}

fn inspect_payload(number: u32, payload: &[u8]) -> io::Result<serde_json::Value> {
    let parsed = Script::parse_slice(payload, DECODE_LIMIT, MARKER_LIMIT)?;
    let end = marker_table_offset(&parsed).unwrap_or_else(|| parsed.script.payload().len());
    let script = parsed.script;
    let mut offset = ENTRY_OFFSET;
    let mut commands = Vec::new();
    while offset + 4 <= end {
        let instruction = script.instruction(offset)?;
        let command = lycoris_engine::commands::DecodedCommand::from_instruction(&instruction)?;
        commands.push(serde_json::json!({
            "offset": offset, "opcode": command.opcode, "name": command.info().name,
            "argument": command.argument, "keep_going": command.keep_going,
            "operands": command.operands,
        }));
        offset = instruction.next_offset();
    }
    Ok(serde_json::json!({"script": number, "present": true,
        "payload_sha256": Sha256::digest_hex(payload), "payload": payload,
        "commands": commands}))
}

/// Inspect event scripts from the same source path used by playback.
pub fn inspect_event_scripts(
    game_path: &Path,
    file: u32,
    scripts: &[u32],
) -> io::Result<serde_json::Value> {
    let (mut assets, build, revision) = lycoris_session_assets::SourceAssets::open(game_path)?;
    let mut rows = Vec::new();
    for number in scripts {
        rows.push(
            match assets.payload(file & 0x8000 != 0, file & 0x7fff, *number)? {
                Some(payload) => inspect_payload(*number, &payload)?,
                None => serde_json::json!({"script": number, "present": false}),
            },
        );
    }
    Ok(
        serde_json::json!({"build": format!("{build:?}"), "source_revision": revision,
        "file": file, "scripts": rows, "evidence_class": "static_event_script_source"}),
    )
}

/// Inspect the same nested map scripts the playback provider resolves.
pub fn inspect_map_scripts(
    game_path: &Path,
    map: u32,
    scripts: &[u32],
) -> io::Result<serde_json::Value> {
    use lycoris_engine::world::EventAssets;
    let (mut assets, build, revision) = lycoris_session_assets::SourceAssets::open(game_path)?;
    let mut rows = Vec::new();
    for number in scripts {
        let Some(payload) = assets.map_script(map, *number)? else {
            rows.push(serde_json::json!({"script": number, "present": false}));
            continue;
        };
        rows.push(inspect_payload(*number, &payload)?);
    }
    Ok(
        serde_json::json!({"build": format!("{build:?}"), "source_revision": revision,
        "map": map, "scripts": rows, "evidence_class": "static_map_script_source"}),
    )
}

fn map_path(payload: &[u8]) -> io::Result<serde_json::Value> {
    let command = |entry: lycoris_engine::trigger_entry::MapDisplayCommand| {
        serde_json::json!({
            "offset": entry.offset,
            "opcode": entry.opcode,
            "name": entry.name(),
            "argument": entry.argument,
            "map": entry.map,
            "debug_gated": entry.debug_gated,
        })
    };
    let strict_parse_ok = Script::parse(payload, DECODE_LIMIT, MARKER_LIMIT).is_ok();
    let mut marker_suppressed = Vec::new();
    let debug_payload = if strict_parse_ok {
        payload
    } else {
        // Debug-block recognition depends only on the bounded instruction
        // stream. Suppress the loader-owned marker table when that table is
        // precisely what strict parsing rejected; retain this mode in JSON.
        marker_suppressed.extend_from_slice(&payload[..payload.len() & !3]);
        if let Some(table) = marker_suppressed.get_mut(8..12) {
            table.fill(0);
        }
        marker_suppressed.as_slice()
    };
    let debug = lycoris_engine::debug_block::scan(debug_payload, DECODE_LIMIT, MARKER_LIMIT);
    let blocks: Vec<(usize, usize)> = debug
        .as_ref()
        .map(|scan| scan.gates.as_slice())
        .unwrap_or_default()
        .iter()
        .filter(|gate| gate.enters_when_set())
        .filter_map(|gate| gate.block)
        .collect();
    // Eight shipped Kods slices have marker entries beyond the loader-provided
    // member extent. `parse_slice` retains the command payload and reports the
    // marker discrepancy, whereas strict `parse` refuses it. Map commands are
    // still bounded by this payload and can be censused without following a
    // bad marker.
    let parsed = Script::parse_slice(payload, DECODE_LIMIT, MARKER_LIMIT)?;
    let trimmed_bytes = parsed.trimmed_bytes;
    let outside_markers = parsed.outside_payload().count();
    let marker_table_offset = marker_table_offset(&parsed);
    let command_end = marker_table_offset.unwrap_or_else(|| parsed.script.payload().len());
    let script = parsed.script;
    // map, debug gated, source load offset
    let mut slots: [Option<MapSource>; 4] = [None; 4];
    let mut all = Vec::new();
    let mut sources = Vec::new();
    let mut command_walk_stop = None;
    let mut offset = ENTRY_OFFSET;
    while offset + 4 <= command_end {
        let instruction = match script.instruction(offset) {
            Ok(instruction) => instruction,
            Err(error) => {
                command_walk_stop = Some(serde_json::json!({
                    "offset": offset,
                    "error": error.to_string(),
                }));
                break;
            }
        };
        let opcode = instruction.opcode();
        let argument = instruction.argument();
        let gated = debug.as_ref().ok().map(|_| {
            blocks
                .iter()
                .any(|(start, stop)| offset >= *start && offset < *stop)
        });
        match opcode {
            0x40 => {
                let slot = usize::from(argument & 3);
                let operand = instruction
                    .operands
                    .as_chunks::<4>()
                    .0
                    .first()
                    .copied()
                    .map(u32::from_le_bytes);
                let map = (argument & 0x80 == 0)
                    .then(|| operand.map(|word| u32::from(word as u16)))
                    .flatten();
                slots[slot] = Some((map, gated, offset));
                let source = (slot == 0).then_some("direct_slot0_load");
                let row = serde_json::json!({
                    "offset": offset,
                    "opcode": opcode,
                    "name": "load_background",
                    "argument": argument,
                    "slot": slot,
                    "operand": operand,
                    "map": map,
                    "debug_gated": gated,
                    "display_source": source,
                });
                if source.is_some() {
                    sources.push(row.clone());
                }
                all.push(row);
            }
            0x42 => all.push(serde_json::json!({
                "offset": offset,
                "opcode": opcode,
                "name": "setting_map_control",
                "argument": argument,
                "slot": argument & 3,
                "debug_gated": gated,
                "display_source": null,
            })),
            0x43 => {
                let slot = usize::from(argument & 3);
                slots[slot] = None;
                all.push(serde_json::json!({
                    "offset": offset,
                    "opcode": opcode,
                    "name": "delete_background_slot",
                    "argument": argument,
                    "slot": slot,
                    "debug_gated": gated,
                    "display_source": null,
                }));
            }
            0x44 => {
                let staged = slots[1];
                let row = match staged {
                    Some((map, load_gated, load_offset)) => serde_json::json!({
                        "offset": offset,
                        "opcode": opcode,
                        "name": "promote_background_slot1",
                        "argument": argument,
                        "source_slot": 1,
                        "source_load_offset": load_offset,
                        "map": map,
                        "debug_gated": combine_gate(gated, load_gated),
                        "display_source": "slot1_load_then_promote",
                    }),
                    None => serde_json::json!({
                        "offset": offset,
                        "opcode": opcode,
                        "name": "promote_background_slot1",
                        "argument": argument,
                        "source_slot": 1,
                        "source_load_offset": null,
                        "map": null,
                        "debug_gated": gated,
                        "display_source": null,
                        "note": "bare promote has no map source in this payload",
                    }),
                };
                if staged.is_some() {
                    sources.push(row.clone());
                    slots[0] = staged.map(|(map, load_gated, load_offset)| {
                        (map, combine_gate(gated, load_gated), load_offset)
                    });
                    slots[1] = None;
                }
                all.push(row);
            }
            _ => {}
        }
        let next = instruction.next_offset();
        if next <= offset {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "event instruction cursor did not advance",
            ));
        }
        offset = next;
    }
    let outside = sources
        .iter()
        .filter(|row| row["debug_gated"].as_bool() == Some(false))
        .count();
    let unknown = sources
        .iter()
        .filter(|row| row["debug_gated"].as_bool().is_none())
        .count();
    let class = if sources.is_empty() {
        "no_display_source"
    } else if outside == 0 && unknown != 0 {
        "display_source_debug_status_unknown"
    } else if outside == 0 {
        "debug_only_display_source"
    } else {
        "has_console_display_source"
    };
    let engine =
        lycoris_engine::trigger_entry::map_display_commands(payload, DECODE_LIMIT, MARKER_LIMIT)
            .into_iter()
            .map(command)
            .collect::<Vec<_>>();
    Ok(serde_json::json!({
        "class": class,
        "initiality": "unclassified: compare source offsets with the event-facts first-content boundary",
        "parse_slice": {
            "trimmed_bytes": trimmed_bytes,
            "outside_markers": outside_markers,
            "marker_table_offset": marker_table_offset,
            "command_end": command_end,
            "debug_scan_mode": if strict_parse_ok { "strict" } else { "marker_table_suppressed" },
            "debug_scan_ok": debug.is_ok(),
            "command_walk_stop": command_walk_stop,
        },
        "display_sources": sources,
        "all_map_control_commands": all,
        "engine_map_display_commands": engine,
    }))
}

fn combine_gate(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    match (left, right) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}

fn schedule_list_maps(payload: &[u8]) -> io::Result<serde_json::Value> {
    let parsed = Script::parse_slice(payload, DECODE_LIMIT, MARKER_LIMIT)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    let marker_table_offset = usize::try_from(parsed.markers.table_word_offset)
        .ok()
        .and_then(|words| words.checked_mul(4))
        .filter(|offset| *offset >= ENTRY_OFFSET && *offset <= parsed.script.payload().len());
    let script = parsed.script;
    let command_end = marker_table_offset.unwrap_or_else(|| script.payload().len());
    let mut offset = ENTRY_OFFSET;
    let mut rows = Vec::new();
    let mut maps = BTreeSet::new();
    while offset + 4 <= command_end {
        let instruction = script
            .instruction(offset)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
        if instruction.opcode() == 0xc1 {
            let operand = instruction
                .operands
                .as_chunks::<4>()
                .0
                .first()
                .copied()
                .map(u32::from_le_bytes);
            let map = operand.map(|word| u32::from(word as u16));
            if let Some(map) = map {
                maps.insert(map);
            }
            rows.push(serde_json::json!({
                "offset": offset,
                "argument": instruction.argument(),
                "operand": operand,
                "map_low16": map,
            }));
        }
        let next = instruction.next_offset();
        if next <= offset {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "schedule instruction cursor did not advance",
            ));
        }
        offset = next;
    }
    Ok(serde_json::json!({
        "payload_bytes": payload.len(),
        "payload_sha256": Sha256::digest_hex(payload),
        "command_end": command_end,
        "candidate_maps": maps,
        "commands_c1": rows,
    }))
}

fn person_list(
    schedules: &ScheduleData,
    person: usize,
    list: usize,
) -> io::Result<serde_json::Value> {
    let block = schedules.person_block(person)?;
    let Some(block) = block else {
        return Ok(serde_json::json!({
            "person": person,
            "list": list,
            "present": false,
        }));
    };
    let Some(payload) = block.list(list) else {
        return Ok(serde_json::json!({
            "person": person,
            "list": list,
            "present": false,
            "available_numbers": block.numbers,
        }));
    };
    let mut row = schedule_list_maps(payload)?;
    if let Some(object) = row.as_object_mut() {
        object.insert("person".to_owned(), serde_json::json!(person));
        object.insert("list".to_owned(), serde_json::json!(list));
        object.insert("present".to_owned(), serde_json::json!(true));
    }
    Ok(row)
}

/// Census all addressable event EVDs in files 186/187 and the unresolved NPC
/// schedule placements. Reads only and returns one bounded JSON value.
pub fn run(game_path: &Path) -> io::Result<serde_json::Value> {
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?;
    let mut files = EventFiles::load(source.as_ref())?;
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    let mut classes = std::collections::BTreeMap::<String, u64>::new();
    for high in [false, true] {
        let count = files.file_count(high)?;
        for file in 0..count as u32 {
            let scripts = match files.scripts(source.as_ref(), high, file) {
                Ok(scripts) => scripts,
                Err(error) => {
                    errors.push(serde_json::json!({
                        "table": if high { 187 } else { 186 },
                        "file": file,
                        "stage": "record",
                        "error": error.to_string(),
                    }));
                    continue;
                }
            };
            for script in scripts {
                let payload = match files.script_payload(source.as_ref(), high, file, script as u32)
                {
                    Ok(Some(payload)) => payload,
                    Ok(None) => continue,
                    Err(error) => {
                        errors.push(serde_json::json!({
                            "table": if high { 187 } else { 186 },
                            "file": file,
                            "script": script,
                            "stage": "payload",
                            "error": error.to_string(),
                        }));
                        continue;
                    }
                };
                let path = match map_path(&payload) {
                    Ok(path) => path,
                    Err(error) => {
                        errors.push(serde_json::json!({
                            "table": if high { 187 } else { 186 },
                            "file": file,
                            "script": script,
                            "stage": "map_path",
                            "error": error.to_string(),
                        }));
                        serde_json::json!({"class":"scan_error"})
                    }
                };
                let class = path["class"].as_str().unwrap_or("unknown").to_owned();
                *classes.entry(class).or_default() += 1;
                let event = if high { file | 0x8000 } else { file };
                rows.push(serde_json::json!({
                    "event": format!("{event}/{script}"),
                    "table": if high { 187 } else { 186 },
                    "file": event,
                    "script": script,
                    "payload_bytes": payload.len(),
                    "payload_sha256": Sha256::digest_hex(&payload),
                    "map_path": path,
                }));
            }
        }
    }

    let schedules = ScheduleData::load(source.as_ref(), DEFAULT_READ_LIMIT as usize)?;
    let schedule_rows = vec![
        person_list(&schedules, 222, 1)?,
        person_list(&schedules, 265, 1)?,
    ];
    source.validate_revision(&revision)?;
    Ok(serde_json::json!({
        "schema": "lycoris-event-entry-census-1",
        "build": build,
        "evidence_class": "static_event_payload_and_schedule_source",
        "profile": "all event payloads; map display command path only; person 222/265 list 1 opcode 0xc1 placements; no script or scene execution",
        "totals": {
            "scripts": rows.len(),
            "classes": classes,
            "errors": errors.len(),
        },
        "errors": errors,
        "person_schedule_lists": schedule_rows,
        "scripts": rows,
    }))
}

#[cfg(test)]
#[path = "../tests/unit/event_entry_census/tests.rs"]
mod tests;
