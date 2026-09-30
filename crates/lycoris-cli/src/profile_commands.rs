use lycoris_core::GameBuild;
use lycoris_engine::{
    game_state::{PersistentGameState, ReadySessionSeed, SessionSeed},
    profile::{self, GameProfile, PERSONAL_FIELDS, ProfileApplyReport},
    profile_init::TitleInitializerReport,
};
use lycoris_formats::source::{AssetSource, DEFAULT_READ_LIMIT, open_source};
use lycoris_session_assets::session_initializer::InitializerAssets;
use std::path::{Path, PathBuf};

/// One prepared, profile-applied seed plus everything a report says about it.
pub struct PreparedProfile {
    pub seed: SessionSeed,
    pub profile: GameProfile,
    pub applied: ProfileApplyReport,
    pub initializer: TitleInitializerReport,
}

/// Load the source's initializer inputs, execute the title script, then apply
/// `profile` (an empty profile when the caller supplied no file).
pub fn prepare(
    source: &dyn AssetSource,
    build: GameBuild,
    source_revision: String,
    profile_path: Option<&Path>,
) -> std::io::Result<PreparedProfile> {
    let assets = InitializerAssets::load(source, build, source_revision)?;
    let (mut seed, initializer) = assets.fresh_r1_executed()?;
    let profile = match profile_path {
        Some(path) => GameProfile::load(path)?,
        None => GameProfile::default(),
    };
    let ready = seed
        .ready_mut()
        .ok_or_else(|| std::io::Error::other("the title initializer produced no seed"))?;
    let applied = profile.apply(&mut ready.state)?;
    Ok(PreparedProfile {
        seed,
        profile,
        applied,
        initializer,
    })
}

pub fn initializer_json(report: &TitleInitializerReport) -> serde_json::Value {
    serde_json::json!({
        "event": "800/2 executed through character data/chara equipment manager",
        "ticks": report.ticks,
        "finished": report.finished,
        "inventory_add": report.inventory_add,
        "inventory_remove": report.inventory_remove,
        "inventory_query": report.inventory_query,
        "inventory_clear": report.inventory_clear,
        "inventory_no_person": report.inventory_no_person,
        "equipment_updates": report.equipment_updates,
        "parameter_writes": report.parameter_writes,
        "parameter_conditions_answered": report.parameter_conditions_answered,
        "parameter_conditions_unowned": report.parameter_conditions_unowned,
        "characters_touched": report.characters_touched,
        "notes": report.notes,
    })
}

pub fn applied_json(profile: &GameProfile, applied: &ProfileApplyReport) -> serde_json::Value {
    serde_json::json!({
        "summary": profile::describe(profile),
        "note": profile.note,
        "flags_set": applied.flags_set,
        "flags_cleared": applied.flags_cleared,
        "global_values_written": applied.global_values_written,
        "characters_touched": applied.characters_touched,
        "fields_written": applied.fields_written,
        "inventory_rows_written": applied.inventory_rows_written,
        "current_character": applied.current_character,
        "party": applied.party.map(|party| party.to_vec()),
        "clock_ticks": applied.clock.map(|clock| clock.counters[0]),
        "corrections": applied.corrections,
    })
}

/// The state a run actually started from, in profile terms.
pub fn state_json(state: &PersistentGameState) -> serde_json::Value {
    let captured = GameProfile::capture(state);
    let flags: Vec<u32> = captured.flags.keys().copied().collect();
    let values: Vec<serde_json::Value> = captured
        .global_values
        .iter()
        .map(|(id, value)| serde_json::json!({"id": id, "value": value}))
        .collect();
    serde_json::json!({
        "current_character": state.config.current_character(),
        "party": state.config.party().to_vec(),
        "world_clock_ticks": state.config.world_clock().counters[0],
        "world_clock_running": state.config.world_clock().running[0],
        "set_flag_count": flags.len(),
        "set_flags": flags,
        "global_values": values,
        "characters_with_state": captured.characters.len(),
    })
}

/// The field table the profile UI enumerates. Every row names the engine
/// accessor that defines it, so the UI never invents a bound.
pub fn field_table_json() -> serde_json::Value {
    let code_of = |key: &str| {
        profile::CHARA_PARA_CODE_FIELDS
            .iter()
            .find(|(_, name)| *name == key)
            .map(|(code, _)| *code)
    };
    PERSONAL_FIELDS
        .iter()
        .map(|field| {
            serde_json::json!({
                "key": field.key,
                "label": field.label,
                "offset": format!("character data+{:#04x}", field.offset),
                "width": format!("{:?}", field.width),
                "min": field.min,
                "max": field.max,
                "read_only": field.read_only,
                "chara_para_code": code_of(field.key),
                "evidence": field.evidence,
            })
        })
        .collect::<Vec<_>>()
        .into()
}

pub(crate) fn character_json(seed: &ReadySessionSeed, character: u32) -> serde_json::Value {
    let Some(record) = seed.state.people.get(character) else {
        return serde_json::json!({"character": character, "present": false});
    };
    let fields: serde_json::Map<String, serde_json::Value> = PERSONAL_FIELDS
        .iter()
        .map(|field| {
            (
                field.key.to_owned(),
                serde_json::json!(profile::read_personal_field(record, field)),
            )
        })
        .collect();

    let table = lycoris_formats::item_parameters::ItemParameters::parse(
        &seed.resources.item_parameters,
        1024,
    );
    let bank = |entries: &[lycoris_engine::inventory::ItemInfo]| {
        entries
            .iter()
            .take_while(|entry| entry.item() != 0)
            .map(|entry| {
                let parameter = table
                    .as_ref()
                    .ok()
                    .and_then(|table| table.record(u32::from(entry.item())).ok());
                serde_json::json!({
                    "item": entry.item(),
                    "quantity": entry.quantity(),
                    "flags": entry.flags(),
                    "equipped": entry.equipped(),
                    "kind": parameter.map(|p| p.kind()),
                    "entity": parameter.map(|p| p.modeling_value()),
                    "equippable": parameter.map(|p| p.equippable()),
                    "special_bank": table
                        .as_ref()
                        .ok()
                        .and_then(|table| {
                            lycoris_engine::inventory::special_bank(table, u32::from(entry.item()))
                                .ok()
                        }),
                })
            })
            .collect::<Vec<_>>()
    };
    serde_json::json!({
        "character": character,
        "present": true,
        "fields": fields,
        "special_bank": bank(&record.inventory.first),
        "normal_bank": bank(&record.inventory.second),
    })
}

fn branch_trace(
    source: &dyn AssetSource,
    build: GameBuild,
    state: &PersistentGameState,
    event: &str,
    ticks: u32,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use lycoris_engine::{
        commands::request::EngineRequest,
        interpreter::ConditionSlots,
        interpreter::{Interpreter, ScriptHost},
        rng::EngineRandom,
    };
    let (file, script) = event
        .split_once('/')
        .ok_or_else(|| format!("expected FILE/SCRIPT, got {event:?}"))?;
    let file: u32 = file.parse()?;
    let script: u32 = script.parse()?;
    let mut files = lycoris_session_assets::EventFiles::load(source)?;
    let Some(payload) = files.script_payload(source, file & 0x8000 != 0, file & 0x7fff, script)?
    else {
        // A sweep names candidate events; an absent one is reported as absent
        // rather than failing the whole report.
        return Ok(serde_json::json!({"event": event, "present": false}));
    };

    #[derive(Default)]
    struct Quiet {
        payload: Option<std::sync::Arc<[u8]>>,
    }
    impl ScriptHost for Quiet {
        fn script_address(
            &mut self,
            _mode: u8,
            _script: u32,
            _character: u16,
            _variant: u16,
        ) -> std::io::Result<Option<std::sync::Arc<[u8]>>> {
            Ok(self.payload.take())
        }
        fn load_script_file(&mut self, _id: i32) -> std::io::Result<()> {
            Ok(())
        }
        fn request(&mut self, _request: EngineRequest) -> std::io::Result<()> {
            Ok(())
        }
        fn diagnostic(&mut self, _event: lycoris_core::DiagnosticEvent) {}
        fn condition_base(
            &mut self,
            _base: u8,
            _word0: u32,
            _word1: u32,
            _slots: &ConditionSlots<'_>,
        ) -> Option<lycoris_engine::condition::BaseResult> {
            None
        }
    }

    let mut interpreter = Interpreter::new(state.flags.clone(), EngineRandom::from_seed(0));
    interpreter.context.build = build;
    interpreter.context.event = u16::try_from(file).ok().map(lycoris_core::EventId);
    interpreter.context.script = u16::try_from(script).ok().map(lycoris_core::ScriptId);
    interpreter.values.global = state.global_values;
    let mut host = Quiet {
        payload: Some(payload),
    };
    let outcome = interpreter.set_script_number(&mut host, 1, script, 0, 0, 0.0)?;
    if outcome.failed {
        return Err(format!("event {file}/{script} could not be installed").into());
    }
    for _ in 0..ticks {
        if interpreter.run(&mut host)?.active.is_empty() {
            break;
        }
    }
    let mut branches = Vec::new();
    let mut offsets = Vec::new();
    for entry in interpreter.trace() {
        offsets.push(entry.offset);
        if entry.opcode != 0x02 || entry.operands.is_empty() {
            continue;
        }
        let id = (entry.operands[0] >> 24) as u8;
        if id == 0 {
            continue;
        }
        branches.push(serde_json::json!({
            "tick": entry.tick,
            "offset": entry.offset,
            "condition_id": id,
            "base": id & 0x7f,
            "word0": entry.operands.get(1),
            "word1": entry.operands.get(2),
            "flag_first": entry.operands.get(1).map(|word| word & 0xffff),
            "flag_count": entry.operands.get(1).map(|word| ((word >> 16) & 0xf) + 1),
            "taken": entry.result == 2,
            "result": entry.result,

            "flag_run": (id & 0x7f == 1)
                .then(|| entry.operands.get(1).map(|word| {
                    lycoris_engine::condition::flag_run(&state.flags, *word)
                }))
                .flatten(),
        }));
    }
    let mut hasher = lycoris_core::sha256::Sha256::new();
    for offset in &offsets {
        hasher.update(&(*offset as u64).to_le_bytes());
    }
    Ok(serde_json::json!({
        "event": event,
        "present": true,
        "ticks": ticks,
        "commands_executed": offsets.len(),
        "command_offset_digest": hasher.finish_hex(),
        "conditional_jumps": branches,
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn report(
    game_path: &Path,
    profile_path: Option<&PathBuf>,
    characters: &[u32],
    compare_static: bool,
    write_profile: Option<&PathBuf>,
    trace_event: &[String],
    trace_ticks: u32,
    out: Option<&PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(path) = out
        && path.exists()
    {
        return Err(format!("refusing to overwrite {}", path.display()).into());
    }
    if let Some(path) = write_profile
        && path.exists()
    {
        return Err(format!("refusing to overwrite {}", path.display()).into());
    }
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = format!("{:?}", source.revision()?);
    let build = lycoris_formats::build::identify(source.as_ref())
        .map(|identity| identity.build)
        .unwrap_or(GameBuild::Unknown);
    let prepared = prepare(
        source.as_ref(),
        build,
        revision.clone(),
        profile_path.map(PathBuf::as_path),
    )?;
    let ready = prepared
        .seed
        .ready()
        .ok_or("the title initializer produced no seed")?;

    // The static table this port used before the script was executable, for a
    // field-by-field difference the audit can quote.
    let comparison = if compare_static {
        let assets = InitializerAssets::load(source.as_ref(), build, revision.clone())?;
        let statical = assets.fresh_r1()?;
        let statical = statical.ready().ok_or("static seed missing")?;
        let mut differing_characters = Vec::new();
        let mut static_rows = 0usize;
        let mut executed_rows = 0usize;
        for character in 0..lycoris_engine::personal::PERSONAL_COUNT as u32 {
            let (Some(left), Some(right)) = (
                statical.state.people.get(character),
                ready.state.people.get(character),
            ) else {
                continue;
            };
            static_rows += left.inventory.entries().count();
            executed_rows += right.inventory.entries().count();
            if left != right && differing_characters.len() < 512 {
                differing_characters.push(character);
            }
        }
        let mut differing_flags = Vec::new();
        for index in 0..profile::EVENT_FLAG_COUNT {
            if statical.state.flags.get(index) != ready.state.flags.get(index)
                && differing_flags.len() < 512
            {
                differing_flags.push(index);
            }
        }
        serde_json::json!({
            "static_inventory_rows": static_rows,
            "executed_inventory_rows": executed_rows,
            "characters_differing": differing_characters.len(),
            "characters_differing_ids": differing_characters,
            "flags_differing": differing_flags,
            "static_note": statical.initializer.note,
        })
    } else {
        serde_json::Value::Null
    };

    if let Some(path) = write_profile {
        let mut captured = GameProfile::capture(&ready.state);
        // The source revision is a whole file census in Debug form; a note is
        // one line, so it names the build only.
        captured.note = format!("captured from the executed title initializer, {build:?} build");
        captured.save(path)?;
    }

    let value = serde_json::json!({
        "tool": "profile-report",
        "game_path": game_path.display().to_string(),
        "build": format!("{build:?}"),
        "source_revision": revision,
        "profile_file": profile_path.map(|path| path.display().to_string()),
        "profile_format": format!("{} {}", profile::PROFILE_FORMAT, profile::PROFILE_VERSION),
        "event_flag_count": profile::EVENT_FLAG_COUNT,
        "initializer": initializer_json(&prepared.initializer),
        "applied_profile": applied_json(&prepared.profile, &prepared.applied),
        "state": state_json(&ready.state),
        "fields": field_table_json(),
        "branch_trace": trace_event
            .iter()
            .map(|event| branch_trace(source.as_ref(), build, &ready.state, event, trace_ticks))
            .collect::<Result<Vec<_>, _>>()?,
        "characters": characters
            .iter()
            .map(|character| character_json(ready, *character))
            .collect::<Vec<_>>(),
        "static_comparison": comparison,
    });
    let text = serde_json::to_string_pretty(&value)?;
    match out {
        Some(path) => std::fs::write(path, text)?,
        None => println!("{text}"),
    }
    Ok(())
}
