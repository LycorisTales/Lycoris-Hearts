use crate::{
    abstraction::CommonCharacters,
    commands::request::EngineRequest,
    condition::BaseResult,
    equipment::{self, InventoryEquipmentUpdate},
    flags::EventFlags,
    game_state::PersistentGameState,
    interpreter::{ConditionSlots, Interpreter, ScriptHost, ScriptValueAccess},
    profile,
    rng::EngineRandom,
};
use lycoris_core::{DiagnosticEvent, EventId, GameBuild, ScriptId};
use lycoris_formats::item_parameters::ItemParameters;
use std::{io, sync::Arc};

pub const TITLE_EVENT: u32 = 800;
pub const TITLE_SCRIPT: u32 = 2;
pub const TITLE_MODE: u8 = 1;
/// The script ends on its own well inside this; the bound only stops a
/// malformed payload from spinning.
const MAX_TICKS: u32 = 256;

/// What one title-initializer run did, and everything it could not do.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TitleInitializerReport {
    pub ticks: u32,
    pub finished: bool,

    pub inventory_add: u64,
    pub inventory_remove: u64,
    pub inventory_query: u64,
    pub inventory_clear: u64,

    pub inventory_no_person: u64,
    pub equipment_updates: u64,

    pub parameter_writes: u64,

    pub parameter_conditions_answered: u64,

    pub parameter_conditions_unowned: u64,
    /// Characters whose personal record this run changed.
    pub characters_touched: usize,
    /// Diagnostics the run produced, already formatted.
    pub notes: Vec<String>,
}

struct TitleHost<'a> {
    state: &'a mut PersistentGameState,
    item_parameters: Arc<[u8]>,
    report: TitleInitializerReport,
    defaults: (u16, u16),
    touched: std::collections::BTreeSet<u32>,
    note_limit: usize,
}

impl TitleHost<'_> {
    fn note(&mut self, message: String) {
        if self.report.notes.len() < self.note_limit {
            self.report.notes.push(message);
        }
    }

    fn common(&self) -> CommonCharacters {
        CommonCharacters {
            current: self.state.config.current_character(),
            party: self.state.config.party(),
        }
    }

    fn resolve_common(&self, number: u32) -> io::Result<u32> {
        if number < 9900 {
            return Ok(number);
        }
        let common = self.common();
        let people = &self.state.people;
        common.resolve(
            number,
            || Ok(None),
            |character| Ok(people.get(u32::from(character)).map(|p| p.ranking_key())),
        )
    }

    fn command_19(
        &mut self,
        argument: u8,
        operands: &[u32],
        values: &mut ScriptValueAccess<'_>,
    ) -> io::Result<()> {
        let mut cursor = operands.iter().copied();
        let character_word = if argument & 1 != 0 {
            cursor.next().unwrap_or(0)
        } else {
            u32::from(self.defaults.0)
        };
        let mode = (argument >> 1) & 3;

        let character = self.resolve_common(character_word & 0xffff)?;
        let result: i32;
        if mode == 3 {
            match self.state.people.get_mut(character) {
                Some(person) => {
                    person.inventory.clear();
                    self.touched.insert(character);
                    self.report.inventory_clear += 1;
                    result = 0;
                }
                None => {
                    self.report.inventory_no_person += 1;
                    result = -1;
                }
            }
        } else {
            let word = cursor.next().unwrap_or(0);
            let mut item = word & 0xffff;
            let mut count = word >> 16;
            let mark = if argument & 0x20 != 0 {
                cursor.next().unwrap_or(0) & 0xffff
            } else {
                0
            };
            if argument & 0x40 != 0 && mode != 2 {
                item = values.get(item as i32)?;
            }
            if argument & 0x80 != 0 {
                count = values.get(count as i32)?;
            }

            // Abstract item numbers 9900..9909 read the caller's locals; a
            // larger number stays the item.
            if (9900..9910).contains(&item) {
                item = values.get((item - 9900 + 1000) as i32)?;
            }

            if self.state.people.get(character).is_none() {
                self.report.inventory_no_person += 1;
                result = -1;
            } else {
                let table_bytes = Arc::clone(&self.item_parameters);
                let table = ItemParameters::parse(&table_bytes, 1024)?;
                let person = self
                    .state
                    .people
                    .get_mut(character)
                    .ok_or_else(|| io::Error::other("personal record vanished"))?;
                match mode {
                    0 => {
                        let before = person.inventory.one_item_num(&table, item)?;
                        person
                            .inventory
                            .set_possession_item(&table, item, count as i32)?;
                        let after = person.inventory.one_item_num(&table, item)?;
                        result = after as i32 - before as i32;
                        if mark & 1 != 0
                            && let Some(index) = person
                                .inventory
                                .search(item, 0)
                                .map(|(index, _)| index as u32)
                            && let Some(entry) = person.inventory.get_mut(index)
                        {
                            entry.set_flags((entry.flags() & !7) | 2);
                        }
                        self.report.inventory_add += 1;
                    }
                    1 => {
                        let before = person.inventory.one_item_num(&table, item)?;
                        person
                            .inventory
                            .set_possession_item(&table, item, -(count as i32))?;
                        let after = person.inventory.one_item_num(&table, item)?;
                        result = before as i32 - after as i32;
                        self.report.inventory_remove += 1;
                    }
                    _ => {
                        let entry = person.inventory.get(count).copied();
                        let published = entry.map_or(0, |entry| u32::from(entry.item()));
                        result = if entry.is_some() { 0 } else { -2 };
                        values.set(item as i32, published);
                        self.report.inventory_query += 1;
                    }
                }
                self.touched.insert(character);
            }
        }

        values.set(17, result as u32);
        Ok(())
    }

    fn command_1a(&mut self, request: equipment::EquipmentRequest) -> io::Result<()> {
        if !request.update_inventory_equipment {
            return Ok(());
        }
        let character = u32::from(request.character);
        if character >= crate::personal::PERSONAL_COUNT as u32 {
            return Ok(());
        }
        let party = self.state.config.party();
        let table_bytes = Arc::clone(&self.item_parameters);
        let table = ItemParameters::parse(&table_bytes, 1024)?;
        equipment::update_personal_equipment(
            &mut self.state.people,
            &table,
            InventoryEquipmentUpdate {
                character,
                item: u32::from(request.item),
                flags: u32::from(request.equipment_flags)
                    | if party.contains(&request.character) {
                        0x100
                    } else {
                        0
                    },

                effects_available: false,
            },
            |_| Ok(()),
            || Ok(false),
        )?;
        self.touched.insert(character);
        self.report.equipment_updates += 1;
        Ok(())
    }
}

impl ScriptHost for TitleHost<'_> {
    fn script_address(
        &mut self,
        _mode: u8,
        _script: u32,
        _character: u16,
        _variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }

    fn load_script_file(&mut self, _id: i32) -> io::Result<()> {
        Ok(())
    }

    fn request(&mut self, request: EngineRequest) -> io::Result<()> {
        if let EngineRequest::Equipment { request, .. } = request {
            self.command_1a(request)?;
        }
        Ok(())
    }

    fn request_with_script_values(
        &mut self,
        request: EngineRequest,
        values: &mut ScriptValueAccess<'_>,
    ) -> io::Result<()> {
        if let EngineRequest::Inventory(inventory) = &request
            && inventory.command.opcode == 0x19
        {
            let argument = inventory.command.argument;
            let operands = inventory.command.operands.clone();
            return self.command_19(argument, &operands, values);
        }
        self.request(request)
    }

    fn executes(&self, opcode: u8) -> bool {
        matches!(opcode, 0x19 | 0x1a)
    }

    fn slot_defaults(&mut self, character: u16, variant: u16) {
        self.defaults = (character, variant);
    }

    fn resolve_common_character(&mut self, code: u32) -> Option<(u16, u16)> {
        self.resolve_common(code)
            .ok()
            .and_then(|number| u16::try_from(number).ok())
            .map(|number| (number, 0))
    }

    fn character_parameter(
        &mut self,
        character: u32,
        variant: u32,
        code: u32,
        store: Option<u32>,
    ) -> Option<u32> {
        let _ = variant;
        let spec = profile::chara_para_code_field(u8::try_from(code).ok()?)?;
        let character = self.resolve_common(character).ok()?;
        match store {
            None => {
                let record = self.state.people.get(character)?;
                Some(profile::read_personal_field(record, spec) as u32)
            }
            Some(value) => {
                if spec.read_only {
                    return None;
                }
                let record = self.state.people.get_mut(character)?;
                let stored = profile::write_personal_field(record, spec, value as i32 as i64);
                self.touched.insert(character);
                self.report.parameter_writes += 1;
                Some(stored as u32)
            }
        }
    }

    fn diagnostic(&mut self, event: DiagnosticEvent) {
        if matches!(event.severity, lycoris_core::Severity::Info) {
            return;
        }
        self.note(format!("{}: {}", event.code, event.message));
    }

    fn condition_base(
        &mut self,
        base: u8,
        word0: u32,
        word1: u32,
        _slots: &ConditionSlots<'_>,
    ) -> Option<BaseResult> {
        if base != 0x07 {
            return None;
        }
        let code = ((word0 >> 16) & 0xff) as u8;
        let control_byte = ((word0 >> 24) & 0xff) as u8;
        let Some(spec) = profile::chara_para_code_field(code) else {
            self.report.parameter_conditions_unowned += 1;
            return None;
        };
        let character = self.resolve_common(word0 & 0xffff).ok()?;
        let record = self.state.people.get(character)?;
        let left = profile::read_personal_field(record, spec);
        self.report.parameter_conditions_answered += 1;

        let control = (((control_byte >> 7) & 1) << 4) | 0x80 | ((control_byte >> 5) & 3);
        Some(BaseResult::compared(control, left as i32, word1 as i32))
    }
}

/// Run event 800/2 over `state`, which must already hold the copied
/// character-parameter records and the title's current character.
pub fn run_title_initializer(
    state: &mut PersistentGameState,
    item_parameters: Arc<[u8]>,
    payload: Arc<[u8]>,
    build: GameBuild,
) -> io::Result<TitleInitializerReport> {
    let mut interpreter = Interpreter::new(state.flags.clone(), EngineRandom::from_seed(0));
    interpreter.context.build = build;
    interpreter.context.event = u16::try_from(TITLE_EVENT).ok().map(EventId);
    interpreter.context.script = u16::try_from(TITLE_SCRIPT).ok().map(ScriptId);
    interpreter.values.global = state.global_values;

    let mut host = TitleHost {
        state,
        item_parameters,
        report: TitleInitializerReport::default(),
        defaults: (0, 0),
        touched: std::collections::BTreeSet::new(),
        note_limit: 64,
    };

    let outcome = interpreter.set_prepared_script_number(
        &mut host,
        payload,
        TITLE_MODE,
        TITLE_SCRIPT,
        0,
        0,
        0.0,
    )?;
    if outcome.failed && !outcome.completed_during_install {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the title initializer script could not be installed",
        ));
    }

    let mut finished = outcome.completed_during_install;
    let mut ticks = 0;
    while !finished && ticks < MAX_TICKS {
        let run = interpreter.run(&mut host)?;
        ticks += 1;
        finished = run.active.is_empty();
    }
    let mut report = std::mem::take(&mut host.report);
    report.ticks = ticks;
    report.finished = finished;
    report.characters_touched = host.touched.len();

    // The flag and value domains the script wrote live in the interpreter; the
    // config allocation is the profile's copy of them.
    let flags: EventFlags = interpreter.flags.clone();
    let values = interpreter.values.global;
    state.update_script_domains(&flags, values);
    Ok(report)
}

pub fn fresh_title_seed(
    source: crate::game_state::SeedSource,
    build: GameBuild,
    source_revision: String,
    character_parameters: &[u8],
    item_parameters: Arc<[u8]>,
    title_script: Arc<[u8]>,
) -> io::Result<(crate::game_state::SessionSeed, TitleInitializerReport)> {
    use crate::game_state::{
        EVENT_FLAG_WORDS, GLOBAL_EVENT_VALUES, InitializerReport, PersistentGameState,
        ReadySessionSeed, ReturnLocation, SeedEntry, SeedProvenance, SeedResources, SeedSource,
        SessionSeed,
    };
    use crate::world::clock::WorldClock;
    use lycoris_core::digest::Digest;

    if !matches!(build, GameBuild::Usa | GameBuild::Debug | GameBuild::Japan) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Invalid game source",
        ));
    }
    if !matches!(
        source,
        SeedSource::NewGame | SeedSource::FreshR1 | SeedSource::DebugR2
    ) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "fresh_title_seed requires New Game, R1 or R2 source",
        ));
    }
    let people = crate::personal::PersonalStore::from_parameter_bytes(character_parameters, false)?;
    let mut state = PersistentGameState {
        flags: EventFlags::from_words([0; EVENT_FLAG_WORDS]),
        global_values: [0; GLOBAL_EVENT_VALUES],
        config: crate::game_state::ConfigState::cleared()?,
        people,
        kh2_abilities: Default::default(),
        kh2_mp: None,
        kh2_shortcuts: Default::default(),
    };
    // Ordinary title selection has packed 928/929 = 0. R1/R2 are the
    // development shortcut's packed value 3; both leave progress at 1.
    for flag in [928, 929] {
        state.flags.set(flag, source != SeedSource::NewGame);
    }
    state.flags.set(930, true);
    state.flags.set(931, false);
    state.config.set_current_character(1);
    state.config.set_party([0; 5]);
    state.update_script_domains(&state.flags.clone(), state.global_values);

    let report = run_title_initializer(
        &mut state,
        Arc::clone(&item_parameters),
        title_script,
        build,
    )?;

    if !report.finished {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "event 800/script 2 did not finish; refusing a partial title seed",
        ));
    }
    if source == SeedSource::NewGame && report.parameter_conditions_unowned != 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "event 800/script 2 left {} character-parameter conditions unowned",
                report.parameter_conditions_unowned
            ),
        ));
    }

    state.config.set_party([1, 0, 0, 0, 0]);

    let entry = if source == SeedSource::NewGame {
        state.config.set_target_time(0, 1, 0);
        state.config.set_startup_script(500, 1);
        SeedEntry {
            hero_position: state.config.hero_position(),
            hero_posture: state.config.hero_posture(),
            ..SeedEntry::default()
        }
    } else {
        let clock = WorldClock {
            counters: [8_424_000, 0],
            selected: 0,
            running: [true, false],
            enabled: true,
            saved: None,
        };
        state.config.set_world_clock(clock);
        state.config.set_target_time(0, 1, 0);
        state.config.set_hero_position([-173.0, -3.0, 247.0, 1.0]);
        state.config.set_hero_posture([0.0, 3.036_873, 0.0, 1.0]);

        let return_location = ReturnLocation {
            map: 754,
            position: [-173, 0, 247],
        };
        let (active_map, returned) = if source == SeedSource::DebugR2 {
            state.config.set_return_location(return_location);
            (994, Some(return_location))
        } else {
            (754, None)
        };
        SeedEntry {
            active_map: Some(active_map),
            return_location: returned,
            global_status: if source == SeedSource::DebugR2 {
                0x40
            } else {
                0
            },
            hero_position: state.config.hero_position(),
            hero_posture: state.config.hero_posture(),
        }
    };
    let note = format!(
        "title initializer event 800/2 executed: {} ticks, finished {}, {} inventory adds, {} removes, {} queries, {} clears, {} equipment updates, {} characters touched, {} condition 07 answers, {} unowned parameter conditions, {} character-parameter stores",
        report.ticks,
        report.finished,
        report.inventory_add,
        report.inventory_remove,
        report.inventory_query,
        report.inventory_clear,
        report.equipment_updates,
        report.characters_touched,
        report.parameter_conditions_answered,
        report.parameter_conditions_unowned,
        report.parameter_writes,
    );
    let jack_inventory_rows = state
        .people
        .get(1)
        .map_or(0, |person| person.inventory.entries().count());
    let seed = SessionSeed::Ready(Box::new(ReadySessionSeed {
        provenance: SeedProvenance {
            source,
            build,
            source_revision,
            character_parameters_sha256: Some(Digest::digest_hex(character_parameters)),
            item_parameters_sha256: Digest::digest_hex(&item_parameters),
            imported_save_sha256: None,
        },
        state,
        resources: SeedResources { item_parameters },
        entry,
        initializer: InitializerReport {
            fixed_flag_writes: 0,
            jack_inventory_rows,
            unresolved_other_character_branches: report.parameter_conditions_unowned != 0,
            note,
        },
    }));
    Ok((seed, report))
}
