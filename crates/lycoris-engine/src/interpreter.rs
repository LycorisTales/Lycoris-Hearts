use crate::{
    command_14,
    commands::{
        DecodedCommand, flow,
        request::{EngineRequest, RequestOrigin},
        table::CommandRoute,
    },
    condition::{ConditionContext, ConditionOutcome},
    defaults::ScriptDefaults,
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
    rng::EngineRandom,
    script::{Cursor, StepEnd, StepReport, entry},
    wait::{TRIGGER_SLOTS, TriggerRecord, WaitState, waiting},
};
use lycoris_core::{DiagnosticEvent, EventId, GameBuild, ScriptId, Severity, Tick};
use lycoris_formats::evd::{Instruction, Script};
use std::{io, sync::Arc};

pub const SLOT_COUNT: usize = 48;

pub const SLOT_BYTES: usize = 0xe0;

pub const LOCAL_VALUES: usize = 10;

/// Command0E's descriptor at SCR_DATA+24/+25/+30. The native pointer is
/// represented as a checked byte offset into the slot's retained EVD payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScriptSignalDescriptor {
    pub argument: u8,
    pub count: u8,
    pub operand_offset: usize,
}

/// One `SCR_DATA` block.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScriptSlot {
    /// Host-only invocation identity for passive preparation hints. It is not
    /// a native value or digest input; replacing a slot always replaces it.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub invocation: Arc<()>,
    pub index: usize,

    pub defaults: ScriptDefaults,
    /// `+0x34` locals and the `+0x01` state byte the 1100-1102 reads use.
    pub values: ScriptValues,
    /// `+0x04`.
    pub script_number: u32,
    /// `+0x08`. Owned here because a Rust session has no single script arena.
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    pub payload: Option<Arc<[u8]>>,
    /// `+0x0C`.
    pub cursor: Cursor,

    pub word_2c: u32,
    /// Latest Command0E descriptor, written even when callback +2C is null.
    pub last_signal: Option<ScriptSignalDescriptor>,

    pub schedule_percent: f32,

    pub pause_mask: u8,
    /// `+0x80`, eight records.
    pub triggers: [Option<TriggerRecord>; TRIGGER_SLOTS],

    pub float_slot: [u32; 4],

    pub angle_slot: [u32; 4],
}

impl ScriptSlot {
    pub(crate) fn empty(index: usize) -> Self {
        Self {
            invocation: Arc::new(()),
            index,
            defaults: ScriptDefaults {
                status: 0,
                character: 0,
                variant: 0,
                object_name: [0; 16],
            },
            values: ScriptValues {
                local: [0; LOCAL_VALUES],
                mode: 0,
            },
            script_number: 0,
            payload: None,
            cursor: Cursor(None),
            word_2c: 0,
            last_signal: None,
            schedule_percent: 0.0,
            pause_mask: 0,
            triggers: [None; TRIGGER_SLOTS],
            float_slot: [0; 4],
            angle_slot: [0; 4],
        }
    }

    pub fn live(&self) -> bool {
        self.cursor.0.is_some_and(|cursor| cursor != 0) || self.defaults.status & 0x40 != 0
    }

    pub fn mode(&self) -> u8 {
        self.defaults.status & 0x0f
    }

    /// Read the last signal's payload without retaining a raw native pointer.
    pub fn last_signal_bytes(&self) -> Option<&[u8]> {
        let signal = self.last_signal?;
        let end = signal
            .operand_offset
            .checked_add(usize::from(signal.count) * 4)?;
        self.payload.as_ref()?.get(signal.operand_offset..end)
    }

    pub fn clear(&mut self) {
        let index = self.index;
        *self = Self::empty(index);
    }

    fn origin(&self, tick: u64) -> RequestOrigin {
        RequestOrigin {
            tick,
            slot: self.index,
            mode: self.mode(),
            script: self.script_number,
        }
    }
}

pub struct ScriptValueAccess<'a> {
    flags: &'a mut EventFlags,
    values: &'a mut EventValues,
    slot: &'a mut ScriptSlot,
    random: &'a mut EngineRandom,
}

impl ScriptValueAccess<'_> {
    pub(crate) fn preparation_caller(
        &self,
        start: usize,
        opened: u64,
    ) -> Option<crate::map_preloading::WarpOwner> {
        Some(crate::map_preloading::WarpOwner {
            slot: self.slot.index,
            invocation: self.slot.invocation.clone(),
            payload: self.slot.payload.clone()?,
            start,
            opened,
            consumed: false,
        })
    }
    pub(crate) fn shared_random(&mut self) -> &mut EngineRandom {
        self.random
    }

    pub(crate) fn animdat_context(
        &self,
        copies: crate::commands::actor_semantics::AnimDatCopies,
    ) -> crate::animation_context::AnimDatContext {
        crate::animation_context::AnimDatContext::from_slot(self.slot, copies)
    }

    pub fn set_flag(&mut self, id: u32, value: bool) {
        self.flags.set(id, value);
    }
    /// Random(n), debug124B00: zero bound consumes no draw.
    pub fn random_bounded(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            0
        } else {
            self.random.draw() % bound
        }
    }

    pub fn flags(&self) -> &EventFlags {
        self.flags
    }

    pub(crate) fn character_context(
        &self,
    ) -> (&ScriptDefaults, &crate::event_values::ScriptValues) {
        (&self.slot.defaults, &self.slot.values)
    }

    pub(crate) fn stand_vectors(&self) -> ([f32; 4], [f32; 4]) {
        (
            self.slot.float_slot.map(f32::from_bits),
            self.slot.angle_slot.map(f32::from_bits),
        )
    }

    pub fn get(&mut self, id: i32) -> io::Result<u32> {
        let Self {
            values,
            slot,
            random,
            ..
        } = self;
        values.get(id, Some(&slot.values), || Ok(random.next_event_value()))
    }

    pub fn set(&mut self, id: i32, value: u32) {
        self.values.set(id, value, Some(&mut self.slot.values));
    }

    pub fn write_slot_field(
        &mut self,
        offset: u16,
        value: crate::commands::actor_semantics::FieldValue,
    ) -> bool {
        use crate::commands::actor_semantics::FieldValue;
        match (offset, value) {
            (0x34..=0x5b, FieldValue::U8(value)) => {
                let byte = usize::from(offset - 0x34);
                let Some(word) = self.slot.values.local.get_mut(byte / 4) else {
                    return false;
                };
                let shift = (byte % 4) * 8;
                *word = (*word & !(0xff << shift)) | (u32::from(value) << shift);
                true
            }
            (0x60, FieldValue::Vec4(value)) => {
                self.slot.float_slot = value.map(f32::to_bits);
                true
            }
            (0x70, FieldValue::Vec4(value)) => {
                self.slot.angle_slot = value.map(f32::to_bits);
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SlotQuery {
    pub character: u16,
    pub variant: u16,
    pub mode: Option<u8>,
    pub script: Option<u32>,
}

/// Where a script started, and why the interpreter believes it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StartOutcome {
    pub slot: Option<usize>,

    pub failed: bool,
    /// The payload resolved and its synchronous header prologue ended normally.
    /// Native returns -1 here too; session bootstrap must not confuse that
    /// successful completion with an unavailable script address.
    pub completed_during_install: bool,

    pub duplicate_refused: bool,
}

/// One executed command, in dispatch order.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TraceEntry {
    pub tick: u64,
    pub slot: usize,
    pub mode: u8,
    pub script: u32,
    pub offset: usize,
    pub opcode: u8,
    pub argument: u8,
    pub operand_count: u8,
    pub keep_going: bool,
    pub operands: Vec<u32>,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub family: crate::snapshot::StaticName,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub name: crate::snapshot::StaticName,
    pub status: CommandRoute,

    pub result: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SlotHold {
    pub slot: usize,
    /// Record index inside the slot's eight at `SCR_DATA+0x80`.
    pub record: usize,
    pub trigger: TriggerRecord,
    pub blocking: bool,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RunReport {
    pub tick: u64,
    pub commands: usize,

    pub blocked: Vec<usize>,
    pub active: Vec<usize>,
    pub budget_exhausted: Vec<usize>,

    pub holds: Vec<SlotHold>,
}

/// Everything the interpreter needs from the rest of the session.
///
/// Every method that returns `Option`/`None` means "this session does not own
/// that subsystem". The interpreter turns each such answer into a typed
/// diagnostic; it never picks a plausible value.
pub trait ScriptHost {
    fn script_address(
        &mut self,
        mode: u8,
        script: u32,
        character: u16,
        variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>>;

    fn load_script_file(&mut self, id: i32) -> io::Result<()>;
    /// Selected event-file request has not completed its load boundary.
    fn script_file_pending(&self) -> bool {
        false
    }
    /// USA Run2C5600 captures the selected row before its slot walk.
    fn script_file_run_bank(&mut self) -> u8 {
        0
    }
    /// USA Run2C57D8 processes that captured row after the slot walk, even
    /// when the interpreter is globally suspended.
    fn finish_script_file_run(
        &mut self,
        _interpreter: &mut Interpreter,
        _bank: u8,
    ) -> io::Result<()> {
        Ok(())
    }

    /// Everything the interpreter decodes but does not execute.
    fn request(&mut self, request: EngineRequest) -> io::Result<()>;

    /// Native primary-pointer result, including -1 before operand reads.
    fn background_global_command(
        &mut self,
        _command: crate::commands::request::BackgroundCommand,
    ) -> io::Result<i32> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Command4C primary owner/result seam is unavailable",
        ))
    }

    fn prepare_script_request(
        &mut self,
        _request: &EngineRequest,
        _interpreter: &mut Interpreter,
    ) -> io::Result<bool> {
        Ok(false)
    }

    fn request_with_script_values(
        &mut self,
        request: EngineRequest,
        values: &mut ScriptValueAccess<'_>,
    ) -> io::Result<()> {
        let _ = values;
        self.request(request)
    }

    fn diagnostic(&mut self, event: DiagnosticEvent);

    fn sync(&self) -> f32 {
        1.0
    }

    fn game_clock(&self) -> i32 {
        0
    }

    fn check_trigger(&mut self, record: TriggerRecord) -> Option<bool> {
        let _ = record;
        None
    }

    /// Mutable native wait record, including loading-mask writeback.
    fn check_trigger_mut(&mut self, record: &mut TriggerRecord) -> Option<bool> {
        self.check_trigger(*record)
    }

    /// The reported session policy for an unanswered host trigger.
    fn unresolved_host_triggers_hold(&self) -> bool {
        crate::wait::DEFAULT_UNRESOLVED_HOST_TRIGGERS_HOLD
    }

    fn unowned_condition_handler_result(&self) -> bool {
        crate::condition::DEFAULT_UNOWNED_HANDLER_RESULT
    }

    fn map_command_wait(&mut self) -> Option<TriggerRecord> {
        None
    }

    /// Command67 preset F (USA2D7E28..2D7E4C): gpFade slot0's endpoint +18,
    /// zero when that fade is absent. `None` means no fade owner.
    fn fade_end_color(&self) -> Option<u32> {
        None
    }

    fn resolve_common_character(&mut self, code: u32) -> Option<(u16, u16)> {
        let _ = code;
        None
    }

    fn resolve_background_object(&mut self, name: Option<&[u8]>) -> Option<u32> {
        let _ = name;
        None
    }

    /// Whether the host applies this opcode's world effect itself.
    ///
    /// The interpreter reports `script.command.unimplemented` for every opcode
    /// it does not execute *and nobody else does either*. A host that owns the
    /// world answers `true` for the opcodes it executes, so the trace never
    /// says "no world effect applied" about a command the session applied. The
    /// typed request is emitted either way.
    fn accuracy_policy(&self) -> crate::accuracy::AccuracyPolicy {
        crate::accuracy::AccuracyPolicy::Strict
    }

    fn accuracy_fault(&self) -> Option<crate::accuracy::UnsupportedBehavior> {
        None
    }

    /// Preview recovery: log a command or script this port could not finish
    /// and kept playing past. A host without a log drops it.
    fn accuracy_limitation(
        &mut self,
        _fault: crate::accuracy::UnsupportedBehavior,
        _action: &str,
    ) -> io::Result<()> {
        Ok(())
    }

    fn command_gap(
        &self,
        command: &DecodedCommand,
        _defaults: &ScriptDefaults,
    ) -> Option<(&'static str, &'static str)> {
        crate::accuracy_guards::command_gap(command)
    }

    /// Synchronous Command0E callback. A nonzero native address is an opaque
    /// identity; hosts must supply its proven semantic owner, never execute it.
    /// Descriptor state is already installed before notification.
    fn script_signal(
        &mut self,
        callback: u32,
        origin: RequestOrigin,
        signal: ScriptSignalDescriptor,
        operands: &[u32],
    ) -> io::Result<()> {
        let _ = (signal, operands);
        Err(crate::accuracy::UnsupportedBehavior::new(
            "SC19",
            format!("script signal callback {callback:#010x} has no recovered consumer"),
            origin.tick,
        )
        .into_error())
    }

    fn executes(&self, opcode: u8) -> bool {
        let _ = opcode;
        false
    }

    fn script_start_is_gated(&self, _mode: u8, _character: u16, _variant: u16) -> bool {
        false
    }
    fn schedule_action(&mut self, _person: u16, _mode: u8, _script: u16) {}
    /// Native world handlers may synchronously stop other SCR_DATA slots.
    /// Run this after releasing the originating slot's value borrow.
    fn flush_script_side_effects(&mut self, _interpreter: &mut Interpreter) -> io::Result<()> {
        Ok(())
    }
    fn scripts_halted(&self) -> bool {
        false
    }
    fn character_halt(&self, _character: u16, _variant: u16) -> u8 {
        0
    }
    fn slot_defaults(&mut self, character: u16, variant: u16) {
        let _ = (character, variant);
    }

    fn character_parameter(
        &mut self,
        character: u32,
        variant: u32,
        code: u32,
        store: Option<u32>,
    ) -> Option<u32> {
        let _ = (character, variant, code, store);
        None
    }

    fn system_parameter(&mut self, code: u32, store: Option<u32>) -> Option<u32> {
        let _ = (code, store);
        None
    }

    /// Native item table getters; flag 0xDC is live interpreter state.
    fn item_parameter(&mut self, item: u32, code: u32, config_flag_dc: bool) -> Option<u32> {
        let _ = (item, code, config_flag_dc);
        None
    }

    /// CharaParaCode_034 287F00: the config flag CCharaPut::GetLifeFlag
    /// 381480 names for this character. `Some(None)` is the native zero
    /// answer (no CharaPut manager, or no record); `None` means this host
    /// does not own the manager.
    fn chara_put_life_flag(&mut self, character: u32, variant: u32) -> Option<Option<u32>> {
        let _ = (character, variant);
        None
    }

    /// CBackGround::GetStandPosition 2735B0 for a Command_14 kind-5 read:
    /// literal stand `stand`'s position, or with `exit_of` the
    /// GetAbstractionStandPosNumber 1010 arm (2C75E8..2C76AC) for that
    /// resolved character's land exit. `None` is the native -1 (the vector
    /// stays unwritten) or a host that does not own the background.
    fn stand_position(&mut self, stand: u32, exit_of: Option<(u16, u16)>) -> Option<[f32; 3]> {
        let _ = (stand, exit_of);
        None
    }

    /// Stand 1012 with config flag 220 set (USA 2C76F0..2C7750): step1_02
    /// SieveByNumberID 3B6DC0 names the battle character whose formation
    /// stand is read. `Some(None)` is its -1; `None` is a host with no
    /// resident battle task.
    fn battle_formation_stand(&mut self, character: u16, variant: u16) -> Option<Option<u32>> {
        let _ = (character, variant);
        None
    }

    fn condition_base(
        &mut self,
        base: u8,
        word0: u32,
        word1: u32,
        slots: &ConditionSlots<'_>,
    ) -> Option<crate::condition::BaseResult> {
        let _ = (base, word0, word1, slots);
        None
    }

    /// Allows native per-candidate event reads without moving the value/RNG
    /// owner out of the interpreter. Call only at the native read sites.
    fn condition_base_with_values(
        &mut self,
        base: u8,
        word0: u32,
        word1: u32,
        slots: &ConditionSlots<'_>,
        get_value: &mut dyn FnMut(i32) -> Option<u32>,
    ) -> Option<crate::condition::BaseResult> {
        let _ = get_value;
        self.condition_base(base, word0, word1, slots)
    }
}

struct HostTriggers<'a> {
    slots: &'a [ScriptSlot],
    host: &'a mut dyn ScriptHost,
}

impl crate::wait::TriggerHost for HostTriggers<'_> {
    fn search_script_slot(&self, query: crate::wait::ScriptQuery, start: i32) -> Option<usize> {
        search_script_slot(
            self.slots,
            SlotQuery {
                character: 0,
                variant: 0,
                mode: query.mode,
                script: query.script.map(u32::from),
            },
            start,
        )
    }
    fn check(&mut self, record: TriggerRecord) -> Option<bool> {
        self.host.check_trigger(record)
    }
    fn check_mut(&mut self, record: &mut TriggerRecord) -> Option<bool> {
        self.host.check_trigger_mut(record)
    }
    fn unresolved_host_triggers_hold(&self) -> bool {
        self.host.unresolved_host_triggers_hold()
    }
}

pub fn search_script_slot(slots: &[ScriptSlot], query: SlotQuery, start: i32) -> Option<usize> {
    let mut index = start.checked_add(1)?;
    while (0..SLOT_COUNT as i32).contains(&index) {
        let slot = slots.get(usize::try_from(index).ok()?)?;
        if slot.live()
            && (query.character == 0
                || (slot.defaults.character == query.character
                    && slot.defaults.variant == query.variant))
            && query.mode.is_none_or(|mode| slot.mode() == mode)
            && query
                .script
                .is_none_or(|script| slot.script_number == script)
        {
            return usize::try_from(index).ok();
        }
        index = index.checked_add(1)?;
    }
    None
}

pub struct ConditionSlots<'a> {
    slots: &'a [ScriptSlot],

    caller: usize,
    config_flags: Option<&'a EventFlags>,
    /// Full-width SC03 operand resolved by the interpreter, never repacked into EVD.
    resolved_script_number: Option<u32>,
    inverted: bool,
}

impl<'a> ConditionSlots<'a> {
    /// The SCR_DATA passed to native condition character abstraction.
    pub fn caller(&self) -> Option<&ScriptSlot> {
        self.slots.get(self.caller)
    }

    #[must_use]
    pub fn new(slots: &'a [ScriptSlot], caller: usize) -> Self {
        Self {
            slots,
            caller,
            config_flags: None,
            resolved_script_number: None,
            inverted: false,
        }
    }

    /// Configuration flags read by native world conditions in this invocation.
    /// These can differ from the session snapshot after an earlier command.
    pub fn with_config_flags(mut self, flags: &'a EventFlags) -> Self {
        self.config_flags = Some(flags);
        self
    }

    pub fn config_flag(&self, id: u32) -> Option<bool> {
        self.config_flags.map(|flags| flags.get(id))
    }

    /// Native preseed used by condition0B's internal comparator loop.
    pub fn inverted(&self) -> bool {
        self.inverted
    }

    pub fn with_inversion(mut self, inverted: bool) -> Self {
        self.inverted = inverted;
        self
    }

    pub fn resolved_script_number(&self) -> Option<u32> {
        self.resolved_script_number
    }

    #[must_use]
    pub fn script_running(
        &self,
        character: u16,
        variant: u16,
        mode: Option<u8>,
        script: u32,
    ) -> bool {
        let query = SlotQuery {
            character,
            variant,
            mode,
            // `t0 = -1`: the search never filters on the script number.
            script: None,
        };
        let mut start = -1i32;
        while let Some(index) = search_script_slot(self.slots, query, start) {
            let Ok(next) = i32::try_from(index) else {
                return false;
            };
            start = next;
            if index == self.caller {
                continue;
            }
            if self
                .slots
                .get(index)
                .is_some_and(|slot| slot.live() && slot.script_number == script)
            {
                return true;
            }
        }
        false
    }
}

/// Identity a diagnostic is stamped with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EventContext {
    pub build: GameBuild,
    pub event: Option<EventId>,
    pub script: Option<ScriptId>,
}

impl Default for EventContext {
    fn default() -> Self {
        Self {
            build: GameBuild::Unknown,
            event: None,
            script: None,
        }
    }
}

/// Bounds this port imposes because the engine has none.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct InterpreterLimits {
    pub commands_per_step: usize,
    /// Largest EVD payload accepted from the host.
    pub script_bytes: usize,
    /// Trace entries retained. Beyond this the trace stops growing and the
    /// overflow is counted, so diagnostic memory stays bounded.
    pub trace_entries: usize,
}

impl Default for InterpreterLimits {
    fn default() -> Self {
        Self {
            commands_per_step: 4096,
            script_bytes: 4 * 1024 * 1024,
            trace_entries: 1 << 20,
        }
    }
}

/// The script machine.
#[derive(Clone)]
pub struct Interpreter {
    slots: Vec<ScriptSlot>,
    pub flags: EventFlags,
    pub values: EventValues,
    pub random: EngineRandom,
    pub context: EventContext,
    pub limits: InterpreterLimits,
    tick: u64,
    trace: Vec<TraceEntry>,
    trace_dropped: u64,
    /// Per-opcode execution counts, index = opcode.
    opcode_counts: [u64; 256],

    command_14: Command14Counts,
    /// The slot whose stop-script cleanup block is being stepped. USA
    /// StopScript 2C5E28..2C5E34 calls `StepProcess(slot, -1)`, so that
    /// block's handlers see slot index -1 ([`Self::native_index_is_cleanup`]).
    native_cleanup: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Command14Counts {
    pub destination: [u64; 16],

    pub source: [u64; 16],
    /// Commands whose store reached state this port owns.
    pub stored: u64,
    /// Commands that recorded at least one operand gap.
    pub gapped: u64,
}

impl Interpreter {
    /// Temporarily lend caller values for one non-reentrant mutation effect.
    pub(crate) fn with_script_value_access<T>(
        &mut self,
        index: usize,
        action: impl FnOnce(Option<&mut ScriptValueAccess<'_>>) -> T,
    ) -> T {
        let Some(slot) = self.slots.get_mut(index) else {
            return action(None);
        };
        let mut access = ScriptValueAccess {
            flags: &mut self.flags,
            values: &mut self.values,
            slot,
            random: &mut self.random,
        };
        action(Some(&mut access))
    }
    pub(crate) fn transaction_snapshot(&self) -> Self {
        Self {
            slots: self.slots.clone(),
            flags: self.flags.clone(),
            values: self.values.clone(),
            random: self.random.clone(),
            context: self.context,
            limits: self.limits,
            tick: self.tick,
            trace: Vec::new(),
            trace_dropped: self.trace_dropped,
            opcode_counts: self.opcode_counts,
            command_14: self.command_14,
            native_cleanup: self.native_cleanup,
        }
    }

    /// Whether the handler stepping slot `index` receives the native slot
    /// index -1: true inside that slot's stop-script cleanup block (USA
    /// StopScript 2C5E34 `StepProcess(slot, -1)`).
    pub(crate) fn native_index_is_cleanup(&self, index: usize) -> bool {
        self.native_cleanup == Some(index)
    }

    pub(crate) fn rollback(&mut self, mut saved: Self, trace_len: usize) {
        saved.trace = std::mem::take(&mut self.trace);
        saved.trace.truncate(trace_len);
        *self = saved;
    }

    pub(crate) fn refresh_scene_random(&mut self) {
        self.values.global[0] = self.random.next_event_value();
    }

    /// A fresh machine with all 48 slots free.
    ///
    /// `flags` and `random` are explicit session inputs: the engine's flag
    /// array comes from the save/config load and its RNG seed from an EE timer
    /// (see [`crate::rng`]), so neither has a defensible default and neither is
    /// invented here.
    pub fn new(flags: EventFlags, random: EngineRandom) -> Self {
        Self {
            slots: (0..SLOT_COUNT).map(ScriptSlot::empty).collect(),
            flags,
            values: EventValues { global: [0; 256] },
            random,
            context: EventContext::default(),
            limits: InterpreterLimits::default(),
            tick: 0,
            trace: Vec::new(),
            trace_dropped: 0,
            opcode_counts: [0; 256],
            command_14: Command14Counts::default(),
            native_cleanup: None,
        }
    }

    pub fn slots(&self) -> &[ScriptSlot] {
        &self.slots
    }
    pub fn slot_mut(&mut self, index: usize) -> Option<&mut ScriptSlot> {
        self.slots.get_mut(index)
    }

    pub fn slot(&self, index: usize) -> Option<&ScriptSlot> {
        self.slots.get(index)
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn trace(&self) -> &[TraceEntry] {
        &self.trace
    }
    pub fn trace_dropped(&self) -> u64 {
        self.trace_dropped
    }
    pub fn opcode_counts(&self) -> &[u64; 256] {
        &self.opcode_counts
    }

    pub fn command_14_counts(&self) -> &Command14Counts {
        &self.command_14
    }
    /// Slots whose cursor or status bit 6 says they are live, in index order.
    pub fn active_slots(&self) -> Vec<usize> {
        self.slots
            .iter()
            .filter(|slot| slot.live())
            .map(|slot| slot.index)
            .collect()
    }

    pub fn signal_digest(&self, base: String) -> String {
        if self
            .slots
            .iter()
            .all(|slot| slot.word_2c == 0 && slot.last_signal.is_none())
        {
            return base;
        }
        let mut hash = lycoris_core::digest::Digest::new();
        hash.update(b"lycoris-script-signals-v1\0");
        hash.update(base.as_bytes());
        for slot in &self.slots {
            hash.update(&slot.word_2c.to_le_bytes());
            hash.update(&[u8::from(slot.last_signal.is_some())]);
            if let Some(signal) = slot.last_signal {
                hash.update(&[signal.argument, signal.count]);
                hash.update(&(signal.operand_offset as u64).to_le_bytes());
                if let Some(bytes) = slot.last_signal_bytes() {
                    hash.update(bytes);
                }
            }
        }
        hash.finish_hex()
    }

    pub fn slots_snapshot(&self) -> Vec<ScriptSlot> {
        self.slots.clone()
    }

    pub fn script_running(&self, mode: u8, script: u32) -> bool {
        search_script_slot(
            &self.slots,
            SlotQuery {
                character: 0,
                variant: 0,
                mode: Some(mode),
                script: Some(script),
            },
            -1,
        )
        .is_some()
    }

    pub fn restore_slots(&mut self, slots: Vec<ScriptSlot>) -> io::Result<()> {
        if slots.len() != SLOT_COUNT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "a checkpoint must carry all {SLOT_COUNT} script state slots; {} were offered",
                    slots.len()
                ),
            ));
        }
        if let Some(bad) = slots
            .iter()
            .enumerate()
            .find(|(index, slot)| slot.index != *index)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "checkpoint slot at position {} carries index {}",
                    bad.0, bad.1.index
                ),
            ));
        }
        self.slots = slots;
        Ok(())
    }

    /// Restore the Run counter. `run` increments before it walks, so a
    /// checkpoint taken after tick N restores N and the next Run is N+1.
    pub fn set_tick(&mut self, tick: u64) {
        self.tick = tick;
    }

    /// Drop the retained command trace, e.g. after a snapshot install
    /// replaced the state its entries describe.
    pub fn clear_trace(&mut self) {
        self.trace.clear();
        self.trace_dropped = 0;
    }

    /// Lower (or raise) the retained-trace ceiling. Entries beyond a lowered
    /// ceiling are released and counted as dropped. The trace is diagnostic
    /// only: no command, digest or checkpoint reads it, so a host that never
    /// inspects it may keep none instead of the default million-entry plateau.
    pub fn set_trace_limit(&mut self, entries: usize) {
        self.limits.trace_entries = entries;
        if self.trace.len() > entries {
            let released = self.trace.len() - entries;
            self.trace_dropped = self.trace_dropped.saturating_add(released as u64);
            self.trace.truncate(entries);
        }
        if self.trace.capacity() > entries.max(self.trace.len()) {
            self.trace.shrink_to(entries);
        }
    }

    /// Reset the per-opcode execution counters, for the same reason.
    pub fn clear_opcode_counts(&mut self) {
        self.command_14 = Command14Counts::default();
        self.opcode_counts = [0; 256];
    }

    fn diagnostic(
        &self,
        severity: Severity,
        code: &str,
        message: String,
        opcode: Option<u8>,
    ) -> DiagnosticEvent {
        DiagnosticEvent {
            severity,
            code: code.to_owned(),
            message,
            build: self.context.build,
            source: None,
            event: self.context.event,
            script: self.context.script,
            opcode,
            tick: Some(Tick(self.tick)),
        }
    }

    pub fn empty_slot(&self, start: usize) -> Option<usize> {
        (start..SLOT_COUNT).find(|&index| self.slots.get(index).is_some_and(|slot| !slot.live()))
    }

    pub fn set_script_number(
        &mut self,
        host: &mut dyn ScriptHost,
        mode: u8,
        script: u32,
        character: u16,
        variant: u16,
        schedule_percent: f32,
    ) -> io::Result<StartOutcome> {
        self.install_script_number(
            host,
            None,
            mode,
            script,
            character,
            variant,
            schedule_percent,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn install_script_number(
        &mut self,
        host: &mut dyn ScriptHost,
        requested_slot: Option<usize>,
        mode: u8,
        script: u32,
        character: u16,
        variant: u16,
        schedule_percent: f32,
    ) -> io::Result<StartOutcome> {
        self.install_script_number_payload(
            host,
            requested_slot,
            None,
            mode,
            script,
            character,
            variant,
            schedule_percent,
        )
    }

    /// Install an already prepared entry without replacing its real world
    /// host. Only this entry's address/loading lookup is bypassed; its prologue
    /// and all nested starts use the supplied host and normal native rules.
    #[allow(clippy::too_many_arguments)]
    pub fn set_prepared_script_number(
        &mut self,
        host: &mut dyn ScriptHost,
        payload: Arc<[u8]>,
        mode: u8,
        script: u32,
        character: u16,
        variant: u16,
        schedule_percent: f32,
    ) -> io::Result<StartOutcome> {
        self.install_script_number_payload(
            host,
            None,
            Some(payload),
            mode,
            script,
            character,
            variant,
            schedule_percent,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn install_script_number_payload(
        &mut self,
        host: &mut dyn ScriptHost,
        requested_slot: Option<usize>,
        prepared_payload: Option<Arc<[u8]>>,
        mode: u8,
        script: u32,
        character: u16,
        variant: u16,
        schedule_percent: f32,
    ) -> io::Result<StartOutcome> {
        if prepared_payload.is_none() && mode & 15 == 1 && host.script_file_pending() {
            let index = requested_slot.or_else(|| self.empty_slot(0));
            let Some(index) = index.filter(|i| *i < SLOT_COUNT) else {
                return Ok(StartOutcome {
                    slot: None,
                    failed: true,
                    completed_during_install: false,
                    duplicate_refused: false,
                });
            };
            let slot = &mut self.slots[index];
            *slot = ScriptSlot::empty(index);
            slot.defaults.status = (mode & 15) | 0x40;
            slot.defaults.character = character;
            slot.defaults.variant = variant;
            slot.script_number = script;
            slot.schedule_percent = schedule_percent;
            return Ok(StartOutcome {
                slot: Some(index),
                failed: false,
                completed_during_install: false,
                duplicate_refused: false,
            });
        }
        let payload = match prepared_payload {
            Some(payload) => Some(payload),
            None => host.script_address(mode, script, character, variant)?,
        };
        let Some(payload) = payload else {
            let private_schedule = self
                .slots
                .iter()
                .skip(SLOT_COUNT)
                .any(|s| s.mode() == 15 && s.defaults.character == character);
            if !private_schedule || !host.script_start_is_gated(mode, character, variant) {
                host.diagnostic(self.diagnostic(
                Severity::Warning,
                "script.start.address_unresolved",
                format!(
                    "get script address(mode {mode}, script {script}, character {character}/{variant}) found no payload; set script number returns -1 and the caller skips its inherit block"
                ),
                None,
            ));
            }
            return Ok(StartOutcome {
                slot: None,
                failed: true,
                completed_during_install: false,
                duplicate_refused: false,
            });
        };
        if payload.len() > self.limits.script_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "script payload of {} bytes exceeds the session limit of {}",
                    payload.len(),
                    self.limits.script_bytes
                ),
            ));
        }
        let index = match requested_slot {
            Some(index) if index < SLOT_COUNT => index,
            Some(index) => {
                host.diagnostic(self.diagnostic(
                    Severity::Warning,
                    "script.start.slot_out_of_range",
                    format!(
                        "explicit script state slot {index} is outside the {SLOT_COUNT}-slot array; set script number returns -1"
                    ),
                    None,
                ));
                return Ok(StartOutcome {
                    slot: None,
                    failed: true,
                    completed_during_install: false,
                    duplicate_refused: false,
                });
            }
            None => {
                let Some(index) = self.empty_slot(0) else {
                    host.diagnostic(self.diagnostic(
                        Severity::Warning,
                        "script.start.no_empty_slot",
                        format!(
                            "all {SLOT_COUNT} script state slots are live; SetScriptNumber returns -1"
                        ),
                        None,
                    ));
                    return Ok(StartOutcome {
                        slot: None,
                        failed: true,
                        completed_during_install: false,
                        duplicate_refused: false,
                    });
                };
                index
            }
        };
        let parsed =
            Script::parse_slice(&payload, self.limits.script_bytes, 65535).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("mode {mode} script {script}: {error}"),
                )
            })?;

        if let Some(found) =
            self.duplicate_slot(parsed.script.flags, mode, script, character, variant)
        {
            if let Some(slot) = self.slots.get_mut(found) {
                slot.values.mode |= 8;
            }
            host.diagnostic(self.diagnostic(
                Severity::Info,
                "script.start.duplicate_refused",
                format!(
                    "mode {mode} script {script} for character {character}/{variant} is already live in slot {found}; its EVD header's duplicate class {} (byte +0x04 bits 1-2, debug) makes set script number mark that slot and return -3",
                    (parsed.script.flags >> 1) & 3
                ),
                None,
            ));
            return Ok(StartOutcome {
                slot: None,
                failed: true,
                completed_during_install: false,
                duplicate_refused: true,
            });
        }
        let header_flags = parsed.script.flags;
        let slot = &mut self.slots[index];
        slot.clear();
        slot.defaults.status = mode & 15;
        slot.script_number = script;
        slot.defaults.character = character;
        slot.defaults.variant = variant;
        slot.cursor = Cursor(Some(lycoris_formats::evd::ENTRY_OFFSET));
        slot.payload = Some(Arc::clone(&payload));
        slot.invocation = Arc::new(());

        if header_flags & 1 != 0 {
            slot.defaults.status |= 0x10;
            self.step_process(host, index)?;
            if self.slots[index].cursor.0.is_none_or(|cursor| cursor == 0) {
                return Ok(StartOutcome {
                    slot: None,
                    failed: true,
                    completed_during_install: true,
                    duplicate_refused: false,
                });
            }
            self.slots[index].defaults.status &= !0x10;
        }

        if mode == 2 {
            self.slots[index].values.mode = (self.slots[index].values.mode & !0x10)
                | if header_flags & 8 == 0 { 0x10 } else { 0 };
        }
        let resolved = entry(&parsed.script, schedule_percent)?;
        if let Some(diagnostic) = resolved.diagnostic {
            host.diagnostic(self.diagnostic(
                Severity::Info,
                "script.entry.no_marker_at_or_below",
                format!("mode {mode} script {script}: {diagnostic:?}; current cursor is retained"),
                None,
            ));
        }
        // 2E4250/2E42D0: an unmatched/zero-percent walk leaves the cursor
        // advanced by the prologue, rather than resetting it to the EVD start.
        if resolved.walk.matched.is_some() {
            self.slots[index].cursor = resolved.cursor;
        }
        Ok(StartOutcome {
            slot: Some(index),
            failed: false,
            completed_during_install: false,
            duplicate_refused: false,
        })
    }

    fn duplicate_slot(
        &self,
        flags: u32,
        mode: u8,
        script: u32,
        character: u16,
        variant: u16,
    ) -> Option<usize> {
        let query = match (flags >> 1) & 3 {
            0 => return None,
            1 => SlotQuery {
                character: 0,
                variant: 0,
                mode: Some(mode & 0x0f),
                script: Some(script),
            },
            2 => SlotQuery {
                character,
                variant,
                mode: None,
                script: None,
            },
            _ => SlotQuery {
                character,
                variant,
                mode: Some(mode & 0x0f),
                script: Some(script),
            },
        };
        let mut start = -1i32;
        while let Some(found) = search_script_slot(&self.slots, query, start) {
            if self
                .slots
                .get(found)
                .is_some_and(|slot| slot.defaults.status & 0x40 == 0)
            {
                return Some(found);
            }
            start = i32::try_from(found).ok()?;
        }
        None
    }

    pub fn stop_slot(&mut self, host: &mut dyn ScriptHost, index: usize) {
        let tick = self.tick;
        let Some(slot) = self.slots.get_mut(index) else {
            return;
        };
        let origin = slot.origin(tick);
        let release = slot.mode() == 1 && slot.defaults.status & 0x40 == 0;
        let script = slot.script_number;
        if release {
            // Native ancillary talk/vibration cleanup precedes the slot memset.
            // A strict owner fault is observed by the caller and rolls this
            // whole Run back, including the following clear.
            let _ = host.request(EngineRequest::ReleaseScriptBuffer { origin, script });
        }
        slot.clear();
    }

    /// Whether Preview keeps playing past this failure. Waits and
    /// cancellations are control flow, not failures.
    fn preview_recovers(host: &dyn ScriptHost, error: &io::Error) -> bool {
        host.accuracy_policy() == crate::accuracy::AccuracyPolicy::Preview
            && !matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            )
    }

    /// Preview keeps playing past a script this port cannot read: its slot
    /// stops where it stands, with no cleanup markers (they live in the same
    /// unreadable bytes). Strict stops the Run, as before.
    fn abandon_unreadable_script(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        executed: usize,
        error: io::Error,
    ) -> io::Result<StepReport> {
        if !Self::preview_recovers(host, &error) {
            return Err(error);
        }
        let mut fault =
            crate::accuracy::UnsupportedBehavior::new("RC01", error.to_string(), self.tick);
        fault.slot = Some(index);
        fault.script = self
            .slots
            .get(index)
            .map(|slot| slot.origin(self.tick).script);
        host.accuracy_limitation(fault, "script stopped")?;
        self.stop_slot(host, index);
        Ok(StepReport {
            executed,
            end: StepEnd::Stopped,
        })
    }

    pub(crate) fn stop_script_slot(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
    ) -> io::Result<()> {
        let Some(slot) = self.slots.get(index) else {
            return Ok(());
        };
        if slot.defaults.status & 0x60 != 0 {
            self.stop_slot(host, index);
            return Ok(());
        }
        if slot.cursor.0.is_none_or(|cursor| cursor == 0) {
            return Ok(());
        }
        let payload = slot.payload.as_ref().map(Arc::clone).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("live script slot {index} has no EVD payload"),
            )
        })?;
        let parsed = Script::parse_slice(&payload, self.limits.script_bytes, 65535)?;
        let script = parsed.script;
        let mut marker = 0usize;
        let cleanup = loop {
            let Some(address) = script.marker(marker)? else {
                break None;
            };
            if (script.instruction(address)?.header >> 28) & 7 == 7 {
                break Some(address);
            }
            marker += 1;
        };
        let Some(cleanup) = cleanup else {
            self.stop_slot(host, index);
            return Ok(());
        };
        if let Some(slot) = self.slots.get_mut(index) {
            slot.cursor = Cursor(Some(cleanup));
        }
        let mut cleanup_executed = 0usize;
        loop {
            // USA StopScript 2C5E28..2C5E34 steps the block as `StepProcess(
            // slot, -1)`; a nested stop restores the outer block's index.
            let outer = self.native_cleanup.replace(index);
            let report = self.step_process(host, index);
            self.native_cleanup = outer;
            let report = report?;
            cleanup_executed = cleanup_executed.saturating_add(report.executed);
            let still_running = self
                .slots
                .get(index)
                .is_some_and(|slot| slot.cursor.0.is_some_and(|cursor| cursor != 0));
            if report.end == StepEnd::BudgetExhausted
                || (still_running && cleanup_executed >= self.limits.commands_per_step)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "script slot {index} exhausted the per-step process command budget in its stop script cleanup block"
                    ),
                ));
            }
            if !still_running {
                return Ok(());
            }
        }
    }

    pub fn stop_mode(&mut self, host: &mut dyn ScriptHost, mode: u8) -> io::Result<()> {
        for index in 0..SLOT_COUNT {
            if self
                .slots
                .get(index)
                .is_some_and(|slot| slot.mode() == mode)
            {
                self.stop_script_slot(host, index)?;
            }
        }
        Ok(())
    }

    /// USA LoadScriptFile2C6B88..2C6BBC cancels old deferred requests on every
    /// call, including a request for the same file. Running slots stay alive
    /// until Run's resource replacement boundary.
    pub fn load_script_file(&mut self, host: &mut dyn ScriptHost, file: i32) -> io::Result<()> {
        for index in 0..SLOT_COUNT {
            if self.slots[index].mode() == 1 && self.slots[index].defaults.status & 0x40 != 0 {
                self.stop_script_slot(host, index)?;
            }
        }
        host.load_script_file(file)
    }

    pub fn stop_loaded_event_scripts(&mut self, host: &mut dyn ScriptHost) -> io::Result<()> {
        for index in 0..SLOT_COUNT {
            if self.slots[index].mode() == 1 && self.slots[index].defaults.status & 0x40 == 0 {
                self.stop_script_slot(host, index)?;
            }
        }
        Ok(())
    }

    pub fn run(&mut self, host: &mut dyn ScriptHost) -> io::Result<RunReport> {
        self.tick = self.tick.wrapping_add(1);
        let sync = host.sync();
        let mut report = RunReport {
            tick: self.tick,
            ..RunReport::default()
        };
        let file_bank = host.script_file_run_bank();
        if host.scripts_halted() {
            // Suspension preserves ownership; a paused script is not finished.
            report.active.extend(
                self.slots
                    .iter()
                    .enumerate()
                    .filter_map(|(index, slot)| slot.live().then_some(index)),
            );
            host.finish_script_file_run(self, file_bank)?;
            return Ok(report);
        }
        for index in 0..SLOT_COUNT {
            if !self.slots.get(index).is_some_and(ScriptSlot::live) {
                continue;
            }
            report.active.push(index);
            if self.slots[index].values.mode & 16 != 0 {
                let slot = &mut self.slots[index];
                slot.pause_mask =
                    host.character_halt(slot.defaults.character, slot.defaults.variant);
            }
            if self.slots[index].pause_mask != 0 {
                continue;
            }

            if self.slots[index].defaults.status & 0x40 != 0 {
                if host.script_file_pending() {
                    continue;
                }
                let pending = self.slots[index].clone();
                let started = self.set_script_number(
                    host,
                    pending.mode(),
                    pending.script_number,
                    pending.defaults.character,
                    pending.defaults.variant,
                    pending.schedule_percent,
                )?;
                if let Some(next) = started.slot {
                    let slot = &mut self.slots[next];

                    if pending.defaults.status & 0x80 != 0 {
                        slot.defaults.object_name = pending.defaults.object_name;
                    } else {
                        slot.defaults.object_name = [0; 16];
                    }
                    slot.defaults.status = (slot.defaults.status & !(0x20 | 0x80))
                        | (pending.defaults.status & (0x20 | 0x80));
                    slot.values.local = pending.values.local;
                    slot.float_slot = pending.float_slot;
                    slot.angle_slot = pending.angle_slot;
                }
                self.slots[index].clear();
                continue;
            }

            // The records are `Copy`, so the type-7 search can read every slot
            // — including this one — without a second mutable borrow. The
            // engine reads the same array live; timer and loading checks
            // write only their own record, then persist below.
            let mut records = self
                .slots
                .get(index)
                .map_or([None; TRIGGER_SLOTS], |slot| slot.triggers);
            let wait = {
                let mut triggers = HostTriggers {
                    slots: &self.slots,
                    host,
                };
                waiting(&mut records, sync, &mut triggers)
            };
            if let Some(mut fault) = host.accuracy_fault() {
                fault.opcode = Some(0x03);
                fault.slot = Some(index);
                fault.script = Some(self.slots[index].script_number);
                fault.offset = self.slots[index].cursor.0;
                return Err(fault.into_error());
            }
            if let Some(slot) = self.slots.get_mut(index) {
                slot.triggers = records;
            }
            for (record, trigger) in &wait.holding {
                report.holds.push(SlotHold {
                    slot: index,
                    record: *record,
                    trigger: *trigger,
                    blocking: !trigger.non_blocking(),
                });
            }
            for diagnostic in wait.diagnostics {
                let mut diagnostic = diagnostic;
                diagnostic.build = self.context.build;
                diagnostic.event = self.context.event;
                diagnostic.script = self.context.script;
                diagnostic.tick = Some(Tick(self.tick));
                host.diagnostic(diagnostic);
            }
            if let Some(slot) = self.slots.get_mut(index) {
                slot.values.mode = (slot.values.mode & !3) | wait.state as u8;
            }
            if wait.state == WaitState::Blocked {
                report.blocked.push(index);
            } else {
                let step = self.step_process(host, index)?;
                report.commands += step.executed;
                if step.end == StepEnd::BudgetExhausted {
                    report.budget_exhausted.push(index);
                    host.diagnostic(self.diagnostic(
                        Severity::Error,
                        "script.step.budget_exhausted",
                        format!(
                            "slot {index} ran {} commands in one Run without yielding; the engine \
                             has no bound here, this session does",
                            step.executed
                        ),
                        None,
                    ));
                }
            }
            if let Some(slot) = self.slots.get_mut(index) {
                slot.values.mode &= !8;
            }
        }
        host.finish_script_file_run(self, file_bank)?;
        Ok(report)
    }

    pub(crate) fn step_animation(
        &mut self,
        host: &mut dyn ScriptHost,
        slot: &mut ScriptSlot,
    ) -> io::Result<StepReport> {
        let index = self.slots.len();
        let mut external = slot.clone();
        external.index = index;
        self.slots.push(external);
        let result = self.step_process(host, index);
        *slot = self.slots.pop().expect("external animation slot");
        result
    }

    pub(crate) fn stop_external(
        &mut self,
        host: &mut dyn ScriptHost,
        slot: &mut ScriptSlot,
    ) -> io::Result<()> {
        let index = self.slots.len();
        let mut external = slot.clone();
        external.index = index;
        self.slots.push(external);
        let result = self.stop_script_slot(host, index);
        *slot = self.slots.pop().expect("external schedule cleanup slot");
        result
    }

    pub fn step_process(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
    ) -> io::Result<StepReport> {
        let budget = self.limits.commands_per_step;
        let mut executed = 0usize;
        while executed < budget {
            let Some(payload) = self
                .slots
                .get(index)
                .and_then(|slot| slot.payload.as_ref().map(Arc::clone))
            else {
                return Ok(StepReport {
                    executed,
                    end: StepEnd::Stopped,
                });
            };
            let parsed = match Script::parse_slice(&payload, self.limits.script_bytes, 65535) {
                Ok(parsed) => parsed,
                Err(error) => return self.abandon_unreadable_script(host, index, executed, error),
            };
            let script = parsed.script;
            loop {
                let mut cursor = self
                    .slots
                    .get(index)
                    .map_or(Cursor(None), |slot| slot.cursor);
                let offset = cursor.0.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "script handler continued with a null cursor",
                    )
                })?;
                let instruction = match script.instruction(offset) {
                    Ok(instruction) => instruction,
                    Err(error) => {
                        let error =
                            io::Error::new(error.kind(), format!("EVD byte {offset:#x}: {error}"));
                        return self.abandon_unreadable_script(host, index, executed, error);
                    }
                };
                cursor.0 = Some(offset + 4);
                let result = self
                    .dispatch(host, index, &script, &instruction, &mut cursor)
                    .map_err(|error| {
                        if error.kind() == io::ErrorKind::Unsupported {
                            return error;
                        }
                        io::Error::new(
                            error.kind(),
                            format!(
                                "EVD byte {offset:#x} opcode {:#04x}: {error}",
                                instruction.opcode()
                            ),
                        )
                    });
                // A command whose header cannot be decoded still has a known
                // length, so Preview steps over it like a failed handler.
                let result = match result {
                    Ok(result) => result,
                    Err(error) if Self::preview_recovers(host, &error) => {
                        let mut fault = crate::accuracy::UnsupportedBehavior::new(
                            "RC01",
                            error.to_string(),
                            self.tick,
                        );
                        fault.opcode = Some(instruction.opcode());
                        fault.offset = Some(offset);
                        fault.slot = Some(index);
                        host.accuracy_limitation(fault, "command skipped")?;
                        0
                    }
                    Err(error) => return Err(error),
                };
                executed += 1;
                if result <= 0 {
                    let Some(current) = cursor.0 else {
                        return Ok(StepReport {
                            executed,
                            end: StepEnd::Stopped,
                        });
                    };
                    if instruction.opcode() < 0xf0 {
                        cursor.0 =
                            Some(current.checked_add(instruction.operands.len()).ok_or_else(
                                || {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "script cursor overflow",
                                    )
                                },
                            )?);
                    }
                }
                if let Some(slot) = self.slots.get_mut(index)
                    && slot.payload.is_some()
                {
                    slot.cursor = cursor;
                }
                let report = |end| StepReport { executed, end };
                if result == 1 {
                    return Ok(report(StepEnd::Yielded));
                }
                if result != 2 && !instruction.keep_going() {
                    return Ok(report(StepEnd::Yielded));
                }
                if executed == budget {
                    return Ok(report(StepEnd::BudgetExhausted));
                }
                let payload_changed = self
                    .slots
                    .get(index)
                    .and_then(|slot| slot.payload.as_ref())
                    .is_none_or(|current| !Arc::ptr_eq(current, &payload));
                if payload_changed {
                    break;
                }
            }
        }
        Ok(StepReport {
            executed: budget,
            end: StepEnd::BudgetExhausted,
        })
    }

    fn dispatch(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        script: &Script<'_>,
        instruction: &Instruction<'_>,
        cursor: &mut Cursor,
    ) -> io::Result<i32> {
        let command = DecodedCommand::from_instruction(instruction)?;
        let row = command.info();
        let origin = self
            .slots
            .get(index)
            .map(|slot| slot.origin(self.tick))
            .unwrap_or(RequestOrigin {
                tick: self.tick,
                slot: index,
                mode: 0,
                script: 0,
            });
        if host.accuracy_policy() == crate::accuracy::AccuracyPolicy::Strict
            && let Some((finding, form)) = host.command_gap(&command, &self.slots[index].defaults)
        {
            let mut fault = crate::accuracy::UnsupportedBehavior::new(finding, form, self.tick);
            fault.opcode = Some(command.opcode);
            fault.offset = Some(command.offset);
            fault.slot = Some(index);
            fault.script = Some(origin.script);
            return Err(fault.into_error());
        }
        if let Some(count) = self.opcode_counts.get_mut(command.opcode as usize) {
            *count = count.saturating_add(1);
        }
        // A handler that refuses because this port does not own the state it
        // reads (`ErrorKind::Unsupported`) is a *sub-mode gap*, not a broken
        // script: it is reported with full context and the command advances
        // inertly, so the trace still records the order of everything after it.
        // Malformed operands (`InvalidData`, `UnexpectedEof`) stay fatal —
        // there the bytes, not the port, are wrong.
        // Host diagnostics only, like `LYCORIS_ANIMATION_PROBE`: read once,
        // bounded, never part of a Run's state, a report or a digest. The
        // value is a millisecond threshold; a command slower than it names
        // itself, at most 4,096 times per process.
        static COMMAND_PROBE: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
        static COMMAND_PROBE_ROWS: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let command_probe = *COMMAND_PROBE.get_or_init(|| {
            std::env::var("LYCORIS_SCRIPT_COMMAND_PROBE")
                .ok()
                .and_then(|value| value.parse::<f64>().ok())
        });
        let command_started = command_probe.map(|_| std::time::Instant::now());
        let result = match self.execute(host, index, script, instruction, &command, cursor, origin)
        {
            Ok(result) => result,
            Err(error)
                if error.kind() == io::ErrorKind::Unsupported
                    && host.accuracy_policy() == crate::accuracy::AccuracyPolicy::Strict =>
            {
                let mut fault = error
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
                    .cloned()
                    .unwrap_or_else(|| {
                        crate::accuracy::UnsupportedBehavior::new(
                            "IN01",
                            error.to_string(),
                            self.tick,
                        )
                    });
                fault.opcode.get_or_insert(command.opcode);
                fault.offset.get_or_insert(command.offset);
                fault.slot.get_or_insert(index);
                fault.script.get_or_insert(origin.script);
                return Err(fault.into_error());
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                self.report(
                    host,
                    self.diagnostic(
                        Severity::Warning,
                        "script.command.submode_unimplemented",
                        format!(
                            "opcode {:#04x} ({}) at byte {:#x}: {error}; the command advanced with \
                             no world effect",
                            command.opcode, row.name, command.offset
                        ),
                        Some(command.opcode),
                    ),
                    Some(command.opcode),
                );
                0
            }
            // Preview keeps playing: a command this port cannot finish
            // (operands it cannot read, an owner it cannot find) advances with
            // no further world effect instead of stopping the game. Waits and
            // cancellations are control flow, not failures.
            Err(error)
                if host.accuracy_policy() == crate::accuracy::AccuracyPolicy::Preview
                    && !matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
            {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                    "RC01",
                    format!(
                        "opcode {:#04x} ({}) at byte {:#x}: {error}",
                        command.opcode, row.name, command.offset
                    ),
                    self.tick,
                );
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                fault.slot = Some(index);
                fault.script = Some(origin.script);
                host.accuracy_limitation(fault, "command skipped")?;
                0
            }
            Err(error) => return Err(error),
        };
        if let Some(mut fault) = host.accuracy_fault() {
            fault.opcode = Some(command.opcode);
            fault.offset = Some(command.offset);
            fault.slot = Some(index);
            fault.script = Some(origin.script);
            return Err(fault.into_error());
        }
        if let (Some(started), Some(threshold)) = (command_started, command_probe) {
            let millis = started.elapsed().as_secs_f64() * 1000.0;
            if millis >= threshold
                && COMMAND_PROBE_ROWS
                    .fetch_update(
                        std::sync::atomic::Ordering::Relaxed,
                        std::sync::atomic::Ordering::Relaxed,
                        |rows| (rows < 4_096).then_some(rows + 1),
                    )
                    .is_ok()
            {
                eprintln!(
                    "SCRIPTCOMMAND tick={} slot={index} mode={} script={} opcode={:#04x} name={} \
                     argument={} ms={millis:.3}",
                    self.tick,
                    origin.mode,
                    origin.script,
                    command.opcode,
                    row.name,
                    command.argument,
                );
            }
        }
        if self.trace.len() < self.limits.trace_entries {
            self.trace.push(TraceEntry {
                tick: self.tick,
                slot: index,
                mode: origin.mode,
                script: origin.script,
                offset: command.offset,
                opcode: command.opcode,
                argument: command.argument,
                operand_count: command.operand_count,
                keep_going: command.keep_going,
                operands: command.operands.clone(),
                family: row.family.as_str(),
                name: row.name,
                status: row.route,
                result,
            });
        } else {
            self.trace_dropped = self.trace_dropped.saturating_add(1);
        }
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        script: &Script<'_>,
        instruction: &Instruction<'_>,
        command: &DecodedCommand,
        cursor: &mut Cursor,
        origin: RequestOrigin,
    ) -> io::Result<i32> {
        // Handlers that read their words straight from the stream see the
        // words a short count leaves out, as on the console; the advance
        // still follows the declared count (`flow::stream_words`). Handlers
        // that decode the raw instruction (0x02, 0x10, 0x14, 0x15, 0x1A, 0x40,
        // 0x67) get the same words through `flow::stream_instruction`.
        let stream_view;
        let stream_instruction;
        let (command, instruction) = match flow::command_stream_words(command, script.payload()) {
            0 => (command, instruction),
            words => {
                stream_view = command.reading_stream(script.payload(), words);
                stream_instruction = flow::stream_instruction(instruction, script.payload(), words);
                (&stream_view, &stream_instruction)
            }
        };
        match command.opcode {
            0x00 => {
                self.stop_slot(host, index);
                *cursor = Cursor(None);
                Ok(1)
            }
            0x01 => self.replace_script(host, index, command, cursor, origin),
            0x04 => self.start_script(host, index, command, origin),
            0x02 => {
                let mut outcome = None;
                let result = crate::control::command_02(instruction, cursor, |kind, operand| {
                    let decision = self.condition(host, index, kind, operand);
                    let value = decision.result;
                    outcome = Some(decision);
                    Ok(value)
                });
                if let Some(outcome) = outcome
                    && let Some(diagnostic) = outcome.diagnostic
                {
                    self.report(host, diagnostic, Some(0x02));
                }
                // USA Command_02 2CDD10..2CDD20 stores any target in SCR+0C.
                // One outside this script's bytes (an event script is its own
                // decompressed allocation, GetScriptAddress 2C6138/2C61DC) has
                // StepProcess decode memory the script does not own, which the
                // console leaves undefined (ReMiX event 807/18's -1000 bytes).
                let outside = match &result {
                    Ok(2) => cursor
                        .0
                        .is_some_and(|target| target >= script.payload().len()),
                    Ok(_) => false,
                    Err(error) => error.kind() == io::ErrorKind::InvalidData,
                };
                if outside {
                    let mut refusal = crate::accuracy::UnsupportedBehavior::new(
                        "SC30",
                        "Command_02 target lies outside its script (undefined console memory)",
                        origin.tick,
                    );
                    refusal.opcode = Some(0x02);
                    refusal.offset = Some(command.offset);
                    refusal.slot = Some(index);
                    return Err(refusal.into_error());
                }
                result
            }
            0x03 => self.trigger(host, index, command),
            0x05 => {
                let decoded = flow::command_05(command)?;
                if let Some(payload) = decoded.condition {
                    let outcome = self.condition(host, index, decoded.condition_id, payload);
                    if let Some(diagnostic) = outcome.diagnostic.clone() {
                        self.report(host, diagnostic, Some(0x05));
                    }
                    if !outcome.result {
                        return Ok(0);
                    }
                }
                self.stop_slot(host, index);
                *cursor = Cursor(None);
                Ok(1)
            }
            0x06 => {
                let decoded = flow::command_06(command)?;
                host.request(EngineRequest::LoadScriptFile {
                    origin,
                    id: decoded.id,
                    high_table: decoded.high_table,
                })?;
                self.load_script_file(host, decoded.id)?;
                Ok(0)
            }
            0x0e => {
                let signal = ScriptSignalDescriptor {
                    argument: command.argument,
                    count: command.operand_count,
                    operand_offset: command.offset + 4,
                };
                let slot = &mut self.slots[index];
                slot.last_signal = Some(signal);
                // Command_0e 2CD0A8 calls +2C when nonzero, but no USA code
                // stores one: CRadiScript() 2C7160 and SetScriptNumber's
                // memsets (2C6490/2C6634/2C66D0) clear it and Command_01
                // 2CDEF8 only copies a slot's own. The arm is dead on the
                // console; SC19 stays for a host that seeds +2C itself.
                let callback = slot.word_2c;
                if callback != 0 {
                    host.script_signal(callback, origin, signal, &command.operands)?;
                }
                Ok(0)
            }
            0x0b => self.stop_script(host, index, command),
            0x0d => self.marker_seek(host, index, script, command, cursor),

            0x0f | 0x2e | 0xa1 | 0xc2 | 0xff => Ok(0),
            0x10 => self.flags.command_10(instruction),

            0x11 | 0x12 | 0x13 | 0xc5 => {
                let request = crate::world::clock::decode(command)?;
                let mut event_value = None;
                if let crate::world::clock::ClockCommand::Write(write) = request
                    && let crate::world::clock::ClockWrite::FromEventValue { value_id } =
                        write.write
                {
                    let Interpreter {
                        slots,
                        values,
                        random,
                        ..
                    } = self;
                    let locals = slots.get(index).map(|slot| slot.values.clone());
                    event_value = Some(values.get(value_id as i32, locals.as_ref(), || {
                        Ok(random.next_event_value())
                    })? as i32);
                }
                self.request_with_script_values(
                    host,
                    index,
                    EngineRequest::WorldClock {
                        origin,
                        request,
                        event_value,
                    },
                )?;

                if command.opcode == 0xc5
                    && let Some(record) = host.map_command_wait()
                {
                    self.install_trigger(host, index, record, origin);
                }
                Ok(0)
            }
            0x14 => self.eval_int_expression(host, index, instruction),
            0x15 => {
                let cleanup = self.native_index_is_cleanup(index);
                let Interpreter {
                    slots,
                    values,
                    random,
                    ..
                } = self;
                let Some(slot) = slots.get_mut(index) else {
                    return Ok(0);
                };
                let has_cursor = cursor.0.is_some();
                let (defaults, locals) = (&mut slot.defaults, &slot.values);
                if cleanup {
                    // A cleanup block passes index -1 (USA StopScript
                    // 2C5E34): SetDefaultCharacter 2C6950 (`sltiu` < 0x30)
                    // refuses it and SetDefaultObjectName 2C6884 (`slti`)
                    // addresses SCR_DATA[-1], before the slot array. Neither
                    // write reaches this slot; the event-value read still runs.
                    let mut unreached = defaults.clone();
                    return unreached.command_15(instruction, has_cursor, |id| {
                        values.get(id, Some(locals), || Ok(random.next_event_value()))
                    });
                }
                defaults.command_15(instruction, has_cursor, |id| {
                    values.get(id, Some(locals), || Ok(random.next_event_value()))
                })
            }
            0x1a => {
                let Some(slot) = self.slots.get(index) else {
                    return Ok(0);
                };
                let mut request = crate::equipment::command_1a(instruction, &slot.defaults)?;
                let locals = slot.values.clone();

                let (character, variant) = self.resolve_character(
                    host,
                    index,
                    u32::from(request.character) | (u32::from(request.variant) << 16),
                );
                request.character = character;
                request.variant = variant;
                request.item = crate::abstraction::item(u32::from(request.item), &locals)? as u16;
                // Equipment effects can mutate config globals synchronously
                // (USA SpeedUp writes global52). Use the same live slot view
                // as party commands before the next instruction executes.
                self.request_with_script_values(
                    host,
                    index,
                    EngineRequest::Equipment { origin, request },
                )?;
                Ok(0)
            }

            0x8e | 0x8f => {
                let (layout, output, value) = if command.opcode == 0x8e {
                    (Some(crate::debug_text::command_8e(command)?), None, None)
                } else {
                    let output = crate::debug_text::command_8f(command)?;
                    let value = match &output {
                        crate::debug_text::Output::Number { value_id, .. } => {
                            let Interpreter {
                                slots,
                                values,
                                random,
                                ..
                            } = self;
                            let locals = slots.get(index).map(|slot| slot.values.clone());
                            Some(
                                values
                                    .get(*value_id as i32, locals.as_ref(), || {
                                        Ok(random.next_event_value())
                                    })
                                    .unwrap_or(0),
                            )
                        }
                        _ => None,
                    };
                    (None, Some(output), value)
                };
                host.request(EngineRequest::DebugText {
                    origin,
                    command: command.clone(),
                    layout,
                    output,
                    value,
                })?;
                Ok(0)
            }
            0x1d => {
                let speed = flow::command_1d(command)?;
                host.request(EngineRequest::GameSpeed { origin, speed })?;
                Ok(0)
            }
            0x40 => {
                let Interpreter {
                    slots,
                    values,
                    random,
                    ..
                } = self;
                let locals = slots.get(index).map(|slot| slot.values.clone());
                let request = crate::background::command_40(instruction, |id| {
                    values.get(i32::from(id), locals.as_ref(), || {
                        Ok(random.next_event_value())
                    })
                })?;
                host.request(EngineRequest::BackgroundLoad { origin, request })?;
                Ok(0)
            }
            0x4c => host.background_global_command(crate::commands::request::BackgroundCommand {
                origin,
                command: command.clone(),
            }),
            0x8b => {
                let defaults = self
                    .slots
                    .get(index)
                    .map(|slot| crate::message::SpeakerEntry {
                        character: slot.defaults.character,
                        variant: slot.defaults.variant,
                    })
                    .unwrap_or_default();
                let decoded = crate::message::BustupDisplay::decode(&command, defaults)?;
                let packed = u32::from(decoded.character.character)
                    | (u32::from(decoded.character.variant) << 16);
                let resolved_character = Some(self.resolve_character(host, index, packed));
                host.request(EngineRequest::Message(
                    crate::commands::request::MessageCommand {
                        origin,
                        command: command.clone(),
                        resolved_character,
                    },
                ))?;
                Ok(0)
            }
            0x67 => {
                // Presets 2..14 colour with the handler's int: the slot index,
                // or -1 for a stop-script cleanup block (StopScript2C5E34)
                // and an animation sequence's private slot (AnimationSeqProc
                // 28BE08).
                let register = if index >= SLOT_COUNT || self.native_index_is_cleanup(index) {
                    u32::MAX
                } else {
                    index as u32
                };
                // The current-colour read is fade-slot state the session owns;
                // an absent owner is reported, never defaulted to black.
                let request = crate::fade::command_67(
                    instruction,
                    || Ok(register),
                    || {
                        host.fade_end_color().ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::Unsupported,
                                "Command67 preset F needs the session's fade slot 0",
                            )
                        })
                    },
                )?;
                if let Some(request) = request {
                    self.request_with_script_values(
                        host,
                        index,
                        EngineRequest::Fade { origin, request },
                    )?;
                }
                Ok(0)
            }
            0xf0 => self.marker(host, index, command, origin),
            _ => {
                let row = command.info();
                if row.route == CommandRoute::NativeDefaultNoOp {
                    return Ok(0);
                }

                if let Some(slot) = self.slots.get(index) {
                    let (character, variant) = (slot.defaults.character, slot.defaults.variant);
                    host.slot_defaults(character, variant);
                }
                // Only report the opcode as unimplemented when nobody executes
                // it. A host that owns the world says so, and then the trace
                // and the session agree about what happened.
                if !host.executes(command.opcode) {
                    self.report(
                        host,
                        self.diagnostic(
                            Severity::Warning,
                            match row.route {
                                CommandRoute::NativeDefaultNoOp => "script.command.unknown",
                                _ => "script.command.unimplemented",
                            },
                            format!(
                                "opcode {:#04x} ({}) at byte {:#x}: \
                                 {} operand words decoded, no world effect applied",
                                command.opcode,
                                row.name,
                                command.offset,
                                command.operands.len(),
                            ),
                            Some(command.opcode),
                        ),
                        Some(command.opcode),
                    );
                }
                self.request_with_script_values(
                    host,
                    index,
                    EngineRequest::from_family(origin, command.clone()),
                )?;

                if matches!(command.opcode, 0x42 | 0x44 | 0xc1)
                    && let Some(record) = host.map_command_wait()
                {
                    self.install_trigger(host, index, record, origin);
                }
                Ok(0)
            }
        }
    }

    fn request_with_script_values(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        request: EngineRequest,
    ) -> io::Result<()> {
        let handled = host.prepare_script_request(&request, self)?;
        // Cleanup blocks can change the host's published calling defaults.
        if let Some(slot) = self.slots.get(index) {
            host.slot_defaults(slot.defaults.character, slot.defaults.variant);
        }
        if handled {
            return host.flush_script_side_effects(self);
        }
        let Interpreter {
            slots,
            values,
            random,
            flags,
            ..
        } = self;
        let Some(slot) = slots.get_mut(index) else {
            return host.request(request);
        };
        let mut access = ScriptValueAccess {
            flags,
            values,
            slot,
            random,
        };
        host.request_with_script_values(request, &mut access)?;
        host.flush_script_side_effects(self)
    }

    fn report(&self, host: &mut dyn ScriptHost, mut event: DiagnosticEvent, opcode: Option<u8>) {
        event.build = self.context.build;
        event.event = self.context.event;
        event.script = self.context.script;
        event.tick = Some(Tick(self.tick));
        if event.opcode.is_none() {
            event.opcode = opcode;
        }
        host.diagnostic(event);
    }

    pub fn field_condition(
        &mut self,
        host: &mut dyn ScriptHost,
        id: u8,
        operand: u64,
    ) -> ConditionOutcome {
        host.slot_defaults(0, 0);
        self.condition(host, usize::MAX, id, operand)
    }

    fn condition(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        id: u8,
        operand: u64,
    ) -> ConditionOutcome {
        if let Some(slot) = self.slots.get(index) {
            let (character, variant) = (slot.defaults.character, slot.defaults.variant);
            host.slot_defaults(character, variant);
        }
        let Interpreter {
            slots,
            flags,
            values,
            random,
            ..
        } = self;
        let locals = slots.get(index).map(|slot| slot.values.clone());
        // The array is lent immutably for the call: base 0x0A's walk reads it,
        // nothing else in the hook may touch it, and `values`/`flags`/`random`
        // are disjoint fields so the condition's own state stays mutable.
        let mut view = ConditionSlots::new(slots.as_slice(), index)
            .with_config_flags(flags)
            .with_inversion(id & 0x80 != 0);
        if id & 0x7f == 0x0a && (operand >> 32) as u32 & 0x2000_0000 != 0 {
            view.resolved_script_number = Some(
                values
                    .get(((operand >> 32) & 0xffff) as i32, locals.as_ref(), || {
                        Ok(random.next_event_value())
                    })
                    .unwrap_or(0),
            );
        }
        let mut draw = || random.next_event_value();
        let mut context = ConditionContext {
            flags,
            values,
            slot: locals.as_ref(),
            random: &mut draw,
        };
        let unowned_handler_result = host.unowned_condition_handler_result();
        crate::condition::check_condition_with_context_policy(
            id,
            operand,
            &mut context,
            &mut |base, w0, w1, context| {
                let mut get = |id| {
                    context
                        .values
                        .get(id, context.slot, || Ok((context.random)()))
                        .ok()
                };
                host.condition_base_with_values(base, w0, w1, &view, &mut get)
            },
            unowned_handler_result,
        )
    }

    /// Start commands read the character word (arg bit4) or the slot's raw
    /// default, then resolve either through the abstraction table.
    fn start_character(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        character_word: Option<u32>,
    ) -> (u16, u16) {
        let word = character_word.or_else(|| {
            self.slots.get(index).map(|slot| {
                u32::from(slot.defaults.character) | (u32::from(slot.defaults.variant) << 16)
            })
        });
        word.map_or((0, 0), |word| self.resolve_character(host, index, word))
    }

    fn resolve_character(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        word: u32,
    ) -> (u16, u16) {
        let number = word & 0xffff;
        let variant = (word >> 16) & 0xff;
        let Some(slot) = self.slots.get(index) else {
            return (number as u16, variant as u16);
        };
        let defaults = slot.defaults.clone_for_abstraction();
        let locals = slot.values.clone();
        // `abstraction::character` calls at most one of the two arms, and which
        // one is decided by the code alone, so the host is asked once up front
        // rather than from two closures that would both need it mutably.
        let pre = if matches!(number, 9900..=9952 | 9970..=9971) {
            host.resolve_common_character(number)
        } else {
            None
        };
        let unresolved = std::cell::Cell::new(false);
        let resolved = crate::abstraction::character(
            number,
            variant,
            &defaults,
            &locals,
            |code| match pre {
                Some((character, _)) => Ok(u32::from(character)),
                None => {
                    unresolved.set(true);
                    Ok(code)
                }
            },
            |code| match pre {
                Some((character, variant)) => Ok((u32::from(character), u32::from(variant))),
                None => {
                    unresolved.set(true);
                    Ok((code, 0))
                }
            },
        );
        if unresolved.get() {
            let code = number;
            self.report(
                host,
                self.diagnostic(
                    Severity::Warning,
                    "script.abstraction.unresolved",
                    format!(
                        "abstract character code {code} needs the session's party/talk state (get abstraction character number, debug); the raw code was kept"
                    ),
                    None,
                ),
                None,
            );
        }
        match resolved {
            Ok((character, variant)) => (character as u16, variant as u16),
            Err(_) => (number as u16, variant as u16),
        }
    }

    fn resolve_command_14_operand(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        operand: command_14::Operand,
    ) -> command_14::Operand {
        match operand {
            command_14::Operand::CharacterParameter {
                character, variant, ..
            } => {
                // USA Command_14 2CC324/2CC650 substitutes SCR_DATA+10/+12 for a
                // zero number before GetAbstractionCharacterNumber 2C7840, so a
                // default such as 9953 is itself resolved through the locals.
                let (character, variant) = match (character, self.slots.get(index)) {
                    (0, Some(slot)) => (
                        u32::from(slot.defaults.character),
                        u32::from(slot.defaults.variant),
                    ),
                    _ => (character, variant),
                };
                let (character, variant) =
                    self.resolve_character(host, index, character | (variant << 16));
                operand.with_character(u32::from(character), u32::from(variant))
            }
            command_14::Operand::ItemParameter { item, .. } => {
                let Some(slot) = self.slots.get(index) else {
                    return operand;
                };

                match crate::abstraction::item(item, &slot.values) {
                    Ok(resolved) => operand.with_item(resolved),
                    Err(_) => operand,
                }
            }
            other => other,
        }
    }

    /// USA Command_14 2CC468..2CC4A8: a kind-5 read takes word `component` of
    /// the position GetAbstractionStandPosNumber 2C7550 wrote, through
    /// cvt.w.s. A failed lookup or a component past w reads stack the call
    /// never wrote, so that operand stays a gap.
    fn command_14_stand_read(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        operand: command_14::Operand,
    ) -> command_14::Operand {
        let command_14::Operand::StandPosition {
            position,
            component,
        } = operand
        else {
            return operand;
        };
        let Some(vector) = self.command_14_stand_vector(host, index, position) else {
            return operand;
        };
        match vector.get(component as usize) {
            Some(&bits) => command_14::Operand::Immediate {
                value: f32::from_bits(bits) as i32 as u32,
            },
            None => operand,
        }
    }

    /// The four position words USA GetAbstractionStandPosNumber 2C7550
    /// writes for `position`; `None` for its -1 or an unowned arm.
    fn command_14_stand_vector(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        position: u32,
    ) -> Option<[u32; 4]> {
        let slot = self.slots.get(index)?;
        // CBackGround::GetStandPosition 2735B0 stores w = 1.0 (273660).
        let one = 1.0f32.to_bits();
        let stand = match position {
            // 2C7778: a literal stand.
            0..1000 => position,
            // 2C75B0: the caller's local +34 names the stand.
            1000..=1009 => slot.values.local[(position - 1000) as usize],
            // 2C76B8/2C7760: the caller's +60 or +70 quadword is the position.
            1011 => return Some(slot.float_slot),
            1013 => return Some(slot.angle_slot),
            1010 => {
                // 2C75E8: the caller's default through 2C7840, then its
                // land exit's stand (+250, else the exit itself).
                let defaults =
                    u32::from(slot.defaults.character) | (u32::from(slot.defaults.variant) << 16);
                let character = self.resolve_character(host, index, defaults);
                let [x, y, z] = host.stand_position(0, Some(character))?;
                return Some([x.to_bits(), y.to_bits(), z.to_bits(), one]);
            }
            // 2C76D0: config flag 220 clear is -1. Set, 2C7718 asks step1_02
            // 3B6DC0 for the caller's battle character and reads its stand.
            1012 if self.flags.get(220) => {
                host.battle_formation_stand(slot.defaults.character, slot.defaults.variant)??
            }
            // Past 1013 is -1.
            _ => return None,
        };
        let [x, y, z] = host.stand_position(stand, None)?;
        Some([x.to_bits(), y.to_bits(), z.to_bits(), one])
    }

    fn eval_int_expression(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        instruction: &Instruction<'_>,
    ) -> io::Result<i32> {
        let decoded = command_14::Command14::decode(instruction)?;
        if self.slots.get(index).is_none() {
            return Ok(0);
        }
        if let Some(count) = self
            .command_14
            .destination
            .get_mut(usize::from(decoded.destination_kind()))
        {
            *count = count.saturating_add(1);
        }
        if let Some(count) = self
            .command_14
            .source
            .get_mut(usize::from(decoded.source_kind()))
        {
            *count = count.saturating_add(1);
        }

        let destination_read =
            self.resolve_command_14_operand(host, index, decoded.destination_read());
        let destination_store =
            self.resolve_command_14_operand(host, index, decoded.destination_store());
        let source = self.resolve_command_14_operand(host, index, decoded.source());
        let destination_read = self.command_14_stand_read(host, index, destination_read);
        let source = self.command_14_stand_read(host, index, source);
        let destination_read = command_14_life_flag_read(host, destination_read);
        let source = command_14_life_flag_read(host, source);
        // A host that owns a parameter code answers the two *reads* here, so
        // the arithmetic runs on the engine's value instead of zero. The store
        // is offered after the operator arm, below, because only then is the
        // value the entry would receive known.
        let config_flag_dc = self.flags.get(0xdc);
        let owned_read = |host: &mut dyn ScriptHost, operand: command_14::Operand| match operand {
            command_14::Operand::CharacterParameter {
                character,
                variant,
                code,
            } => match host.character_parameter(character, variant, code, None) {
                Some(value) => command_14::Operand::Immediate { value },
                None => operand,
            },
            command_14::Operand::SystemParameter { code } => {
                match host.system_parameter(code, None) {
                    Some(value) => command_14::Operand::Immediate { value },
                    None => operand,
                }
            }
            command_14::Operand::ItemParameter {
                item,
                code: code @ 0..=5,
            } => match host.item_parameter(item, code, config_flag_dc) {
                Some(value) => command_14::Operand::Immediate { value },
                None => operand,
            },
            other => other,
        };
        let destination_read = owned_read(host, destination_read);
        let source = owned_read(host, source);
        let Interpreter {
            slots,
            flags,
            values,
            random,
            ..
        } = self;
        let Some(slot) = slots.get_mut(index) else {
            return Ok(0);
        };
        let mut state = command_14::Command14State {
            flags,
            values,
            locals: &mut slot.values,
            float_slot: &mut slot.float_slot,
            angle_slot: &mut slot.angle_slot,
        };
        let outcome = command_14::run(
            decoded.operator(),
            destination_read,
            destination_store,
            source,
            &mut state,
            || Ok(random.next_event_value()),
        )?;
        if outcome.stored {
            self.command_14.stored = self.command_14.stored.saturating_add(1);
        }

        let mut gaps = outcome.gaps;
        gaps.retain(|gap| {
            let Some(value) = gap.value else { return true };
            if gap.role != command_14::Role::Destination {
                return true;
            }
            match gap.operand {
                // CharaParaCode_034 287F00: SetLifeFlagState 381A10 stores
                // `value != 0` into the life flag's config flag.
                command_14::Operand::CharacterParameter {
                    character,
                    variant,
                    code: 34,
                } => match host.chara_put_life_flag(character, variant) {
                    Some(Some(flag)) => {
                        self.flags.set(flag, value != 0);
                        false
                    }
                    Some(None) => false,
                    None => true,
                },
                command_14::Operand::CharacterParameter {
                    character,
                    variant,
                    code,
                } => host
                    .character_parameter(character, variant, code, Some(value))
                    .is_none(),
                command_14::Operand::SystemParameter { code } => {
                    host.system_parameter(code, Some(value)).is_none()
                }
                _ => true,
            }
        });
        let outcome = command_14::Outcome { gaps, ..outcome };
        if host.accuracy_policy() == crate::accuracy::AccuracyPolicy::Strict
            && let Some(gap) = outcome.gaps.first()
        {
            let finding = match gap.operand {
                command_14::Operand::SystemParameter { .. } => "SC15",
                command_14::Operand::ItemParameter { .. } => "SC16",
                _ => "IN01",
            };
            return Err(crate::accuracy::UnsupportedBehavior::new(
                finding,
                command_14_gap_message(&decoded, gap),
                self.tick,
            )
            .into_error());
        }
        if !outcome.gaps.is_empty() {
            self.command_14.gapped = self.command_14.gapped.saturating_add(1);
        }
        for gap in &outcome.gaps {
            self.report(
                host,
                self.diagnostic(
                    Severity::Warning,
                    "script.command.submode_unimplemented",
                    command_14_gap_message(&decoded, gap),
                    Some(0x14),
                ),
                Some(0x14),
            );
        }
        Ok(0)
    }

    fn start_script(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        command: &DecodedCommand,
        origin: RequestOrigin,
    ) -> io::Result<i32> {
        let decoded = flow::start_script(command)?;
        if let Some(payload) = decoded.condition {
            let outcome = self.condition(host, index, decoded.condition_id, payload);
            if let Some(diagnostic) = outcome.diagnostic.clone() {
                self.report(host, diagnostic, Some(command.opcode));
            }
            if !outcome.result {
                return Ok(0);
            }
        }
        // USA Command_04 2CD6C8..2CD6E4: without arg bit4 the SCR_DATA
        // default (+0x10/+0x12) is read, and either source then passes
        // through GetAbstractionCharacterNumber 2C7840 before SetScriptNumber,
        // so a default such as 9953 selects the actor packed in local1000.
        let (character, variant) = self.start_character(host, index, decoded.character_word);
        let outcome = self.set_script_number(
            host,
            decoded.mode,
            u32::from(decoded.script),
            character,
            variant,
            0.0,
        )?;

        let schedule_person = self
            .slots
            .get(index)
            .filter(|s| s.mode() == 15)
            .map(|s| s.defaults.character);
        let Some(new_index) = outcome.slot else {
            if let Some(person) = schedule_person {
                host.schedule_action(person, decoded.mode, decoded.script);
            }
            return Ok(0);
        };
        // A start that succeeded is the engine's own event chaining: the
        // `start_script`/`start_script_stacked` edge `docs/event_chain`'s
        // `extract_events.py` reads out of the shipped payloads is exactly this
        // command. Reported so a run can be read as a chain without an
        // event-specific rule anywhere in the port.
        self.report(
            host,
            self.diagnostic(
                Severity::Info,
                "script.start.chained",
                format!(
                    "slot {index} started mode-{} script {} in slot {new_index} \
                     (argument bit 7 = wait-for-it: {}); handler debug {}",
                    decoded.mode,
                    decoded.script,
                    decoded.wait_for_started,
                    if command.opcode == 0x01 {
                        "0x002EBDD0"
                    } else {
                        "0x002EB560"
                    }
                ),
                Some(command.opcode),
            ),
            Some(command.opcode),
        );

        let source = self.slots.get(index).cloned();
        if let (Some(source), Some(target)) = (source, self.slots.get_mut(new_index)) {
            // USA Command_04 2CD758 calls SetDefaultCharacter(new, src+10,
            // src+12): a live target outside script modes 2/4 (2C69A0) takes
            // the source's raw default, and no character word overrides it.
            if decoded.inherit & 0x01 != 0 && target.live() && !matches!(target.mode(), 2 | 4) {
                target.defaults.character = source.defaults.character;
                target.defaults.variant = source.defaults.variant;
            }
            if decoded.inherit & 0x02 != 0 {
                target.defaults.object_name = source.defaults.object_name;
                target.defaults.status =
                    (target.defaults.status & 0x7f) | (source.defaults.status & 0x80);
            }
            if decoded.inherit & 0x04 != 0 {
                target.values.local = source.values.local;
            }
        }

        if decoded.inherit & 0x08 != 0 {
            if let (Some(source), Some(target)) = (
                self.slots
                    .get(index)
                    .map(|slot| (slot.float_slot, slot.angle_slot)),
                self.slots.get_mut(new_index),
            ) {
                target.float_slot = source.0;
                target.angle_slot = source.1;
            }
            self.report(
                host,
                self.diagnostic(
                    Severity::Info,
                    "script.start.inherit_float_slots",
                    format!(
                        "start-script inherit bit 3 copied script state+0x60 and +0x70 into slot {new_index} as two quadwords; no command this port executes writes those slots, so both are still zero"
                    ),
                    Some(command.opcode),
                ),
                Some(command.opcode),
            );
        }
        if decoded.wait_for_started {
            let record = TriggerRecord {
                loading: Default::default(),
                kind: 7,
                argument: 0,
                flags: 0,
                payload: u32::from(decoded.script)
                    | (u32::from(decoded.mode) << 16)
                    | ((new_index as u32 & 0xff) << 24),
            };
            self.install_trigger(host, index, record, origin);
        }

        // USA 2CD858 `slt s1, s7`: a cleanup block's caller index is -1
        // (StopScript 2C5E34), so its starts are never stepped here.
        if index < SLOT_COUNT && new_index < index && !self.native_index_is_cleanup(index) {
            self.step_process(host, new_index)?;
        }
        if let Some(person) = schedule_person {
            host.schedule_action(person, decoded.mode, decoded.script);
        }
        Ok(0)
    }

    fn replace_script(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        command: &DecodedCommand,
        cursor: &mut Cursor,
        _origin: RequestOrigin,
    ) -> io::Result<i32> {
        let decoded = flow::start_script(command)?;
        if let Some(payload) = decoded.condition {
            let outcome = self.condition(host, index, decoded.condition_id, payload);
            if let Some(diagnostic) = outcome.diagnostic.clone() {
                self.report(host, diagnostic, Some(0x01));
            }
            if !outcome.result {
                return Ok(0);
            }
        }
        // USA Command_01 2CDDF0..2CDE0C resolves its character as Command_04.
        let (character, variant) = self.start_character(host, index, decoded.character_word);

        let Some(snapshot) = self.slots.get(index).cloned() else {
            return Ok(1);
        };
        // A cleanup block passes index -1 (USA StopScript 2C5E34), so
        // SetScriptNumber 2C63D8 takes GetEmptySlot's first free slot; the
        // restores at 2CDED4.. still write the caller's own SCR_DATA.
        let requested = (!self.native_index_is_cleanup(index)).then_some(index);
        self.stop_slot(host, index);
        *cursor = Cursor(None);
        let outcome = self.install_script_number(
            host,
            requested,
            decoded.mode,
            u32::from(decoded.script),
            character,
            variant,
            0.0,
        )?;
        let Some(new_index) = outcome.slot else {
            return Ok(1);
        };
        debug_assert!(requested.is_none() || new_index == index);
        if let Some(target) = self.slots.get_mut(index) {
            target.defaults.character = snapshot.defaults.character;
            target.defaults.variant = snapshot.defaults.variant;
            target.defaults.object_name = snapshot.defaults.object_name;
            target.word_2c = snapshot.word_2c;
            target.values.local = snapshot.values.local;
            target.float_slot = snapshot.float_slot;
            target.angle_slot = snapshot.angle_slot;

            target.defaults.status =
                (target.defaults.status & 0x7f) | (snapshot.defaults.status & 0x80);
            *cursor = target.cursor;
        }
        self.report(
            host,
            self.diagnostic(
                Severity::Info,
                "script.start.replaced",
                format!(
                    "slot {index} replaced itself with mode-{} script {} in the same script state slot; handler debug",
                    decoded.mode, decoded.script
                ),
                Some(0x01),
            ),
            Some(0x01),
        );

        if snapshot.defaults.status & 0x40 != 0 {
            Ok(0)
        } else if snapshot.defaults.status & 0x20 == 0 {
            Ok(2)
        } else {
            self.report(
                host,
                self.diagnostic(
                    Severity::Error,
                    "script.start.replacement_reload_refused",
                    format!(
                        "slot {index} carried script state status bit 5 during opcode 0x01; the handler takes its error path at debug"
                    ),
                    Some(0x01),
                ),
                Some(0x01),
            );
            Ok(1)
        }
    }

    fn install_trigger(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        mut record: TriggerRecord,
        _origin: RequestOrigin,
    ) {
        record.loading = Default::default();
        let free = self
            .slots
            .get(index)
            .and_then(|slot| slot.triggers.iter().position(Option::is_none));
        match free {
            Some(position) => {
                if let Some(slot) = self.slots.get_mut(index)
                    && let Some(entry) = slot.triggers.get_mut(position)
                {
                    *entry = Some(record);
                }
            }
            None => self.report(
                host,
                self.diagnostic(
                    Severity::Error,
                    "script.trigger.slots_full",
                    format!(
                        "slot {index}: all {TRIGGER_SLOTS} wait records are in use; the engine raises error 0x32 here and drops the record"
                    ),
                    Some(0x03),
                ),
                Some(0x03),
            ),
        }
    }

    fn trigger(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        command: &DecodedCommand,
    ) -> io::Result<i32> {
        let mut build = flow::command_03(command)?;
        let origin = self
            .slots
            .get(index)
            .map(|slot| slot.origin(self.tick))
            .unwrap_or(RequestOrigin {
                tick: self.tick,
                slot: index,
                mode: 0,
                script: 0,
            });

        if let Some(selector) = build.object_name {
            let name = match selector {
                flow::TriggerObjectName::Inline(bytes) => {
                    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(16);
                    Some((bytes, end))
                }

                flow::TriggerObjectName::SlotDefault => self.slots.get(index).and_then(|slot| {
                    (slot.defaults.status & 0x80 != 0).then(|| {
                        let bytes = slot.defaults.object_name;
                        let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(16);
                        (bytes, end)
                    })
                }),
                flow::TriggerObjectName::Root => None,
            };

            if build.record.flags & 1 != 0 && name.is_none() {
                self.report(
                    host,
                    self.diagnostic(
                        Severity::Warning,
                        "script.trigger.object_name_missing",
                        "opcode 0x03 type 10 flags bit 0 with no object name raises error(224) / report error(0x272C, 2) and searches \"Root\" instead"
                            .to_owned(),
                        Some(0x03),
                    ),
                    Some(0x03),
                );
            }
            let resolved = match name {
                Some((bytes, end)) => host.resolve_background_object(Some(&bytes[..end])),
                None => host.resolve_background_object(None),
            };
            match resolved {
                Some(0) => {
                    self.report(
                        host,
                        self.diagnostic(
                            Severity::Warning,
                            "script.trigger.object_unresolved",
                            "opcode 0x03 type 10: search name found no node, which is the engine's error(229) / report error(0x2716, 4) arm; the handler returns -1 and no record is installed"
                                .to_owned(),
                            Some(0x03),
                        ),
                        Some(0x03),
                    );
                    return Ok(0);
                }
                Some(node) => build.record.payload = node,
                None => {
                    if host.accuracy_policy() == crate::accuracy::AccuracyPolicy::Strict {
                        let mut fault = crate::accuracy::UnsupportedBehavior::new(
                            "SC03",
                            "background trigger object lookup has no owner",
                            self.tick,
                        );
                        fault.opcode = Some(0x03);
                        return Err(fault.into_error());
                    }
                    self.report(
                        host,
                        self.diagnostic(
                            Severity::Warning,
                            "script.trigger.payload_unresolved",
                            "trigger type 0x0a resolves its payload against the background object table at build time; no host owns that table in this session, so the record's node stays zero"
                                .to_owned(),
                            Some(0x03),
                        ),
                        Some(0x03),
                    );
                }
            }
        }
        if let Some(word) = build.unresolved_payload {
            match build.record.kind {
                0x06 => {
                    let (character, variant) = self.resolve_character(host, index, word);
                    build.record.payload = u32::from(character) | (u32::from(variant) << 16);
                }
                _ => {
                    self.report(
                        host,
                        self.diagnostic(
                            Severity::Warning,
                            "script.trigger.payload_unresolved",
                            format!(
                                "trigger type {:#04x} resolves its payload against the background object table at build time; the raw operand word {word:#010x} is stored instead",
                                build.record.kind
                            ),
                            Some(0x03),
                        ),
                        Some(0x03),
                    );
                    build.record.payload = word;
                }
            }
        }
        match build.action {
            flow::TriggerAction::Install => self.install_trigger(host, index, build.record, origin),
            flow::TriggerAction::CheckNow => {
                let sync = host.sync();
                let mut record = build.record;
                let outcome = {
                    let mut triggers = HostTriggers {
                        slots: &self.slots,
                        host,
                    };
                    crate::wait::checking(&mut record, sync, &mut triggers)
                };
                if let Some(diagnostic) = outcome.diagnostic {
                    self.report(host, diagnostic, Some(0x03));
                }
                if let Some(slot) = self.slots.get_mut(index) {
                    slot.values.mode = (slot.values.mode & !4) | (u8::from(outcome.waiting) << 2);
                }
            }
            flow::TriggerAction::ClearMatching => {
                if let Some(slot) = self.slots.get_mut(index) {
                    for entry in &mut slot.triggers {
                        if entry.is_some_and(|record| record.kind == build.record.kind) {
                            *entry = None;
                        }
                    }
                }
            }
        }
        Ok(0)
    }

    fn stop_script(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        command: &DecodedCommand,
    ) -> io::Result<i32> {
        let decoded = flow::command_0b(command)?;

        if let Some(slot) = self.slots.get(index)
            && slot.mode() == decoded.mode
            && slot.script_number == u32::from(decoded.script)
        {
            return Ok(0);
        }
        if let Some(payload) = decoded.condition {
            let outcome = self.condition(host, index, decoded.condition_id, payload);
            if let Some(diagnostic) = outcome.diagnostic.clone() {
                self.report(host, diagnostic, Some(0x0b));
            }
            if !outcome.result {
                return Ok(0);
            }
        }
        // USA Command_0b 2CD400..2CD44C: the word (arg bit4) or the caller's
        // +10/+12 default both pass through GetAbstractionCharacterNumber.
        let (character, variant) = if matches!(decoded.mode, 2 | 4) {
            self.start_character(host, index, decoded.character_word)
        } else {
            (0, 0)
        };
        let query = SlotQuery {
            character,
            variant,
            mode: Some(decoded.mode),
            script: Some(u32::from(decoded.script)),
        };

        if let Some(found) = search_script_slot(&self.slots, query, -1) {
            self.stop_script_slot(host, found)?;
        }
        Ok(0)
    }

    fn marker_seek(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        script: &Script<'_>,
        command: &DecodedCommand,
        cursor: &mut Cursor,
    ) -> io::Result<i32> {
        let decoded = flow::command_0d(command)?;
        let target_index: i64 = match decoded.selector {
            0 => i64::from(command.word(0)? as i32),
            1 => {
                let word0 = command.word(0)?;
                let flags = &self.flags;
                i64::from(flow::flag_run_index(word0, |id| flags.get(id)) as i32)
            }
            2 => {
                let word0 = command.word(0)?;
                let Interpreter {
                    slots,
                    values,
                    random,
                    ..
                } = self;
                let locals = slots.get(index).map(|slot| slot.values.clone());
                i64::from(values.get(word0 as i32, locals.as_ref(), || {
                    Ok(random.next_event_value())
                })? as i32)
            }
            3 => i64::from(flow::clock_index(host.game_clock())),
            selector => {
                self.report(
                    host,
                    self.diagnostic(
                        Severity::Info,
                        "script.command.native_noop",
                        format!(
                            "opcode 0x0d selector {selector} has no arm in the engine's ladder; the index stays -1 and the seek is a no-op"
                        ),
                        Some(0x0d),
                    ),
                    Some(0x0d),
                );
                -1
            }
        };
        if target_index < 0 {
            return Ok(0);
        }

        let mut remembered = command.offset + 4 + usize::from(command.operand_count) * 4;
        let mut marker = 0usize;
        loop {
            let Some(address) = script.marker(marker)? else {
                if decoded.advance_if_lower {
                    return Ok(0);
                }
                *cursor = Cursor(Some(remembered));
                return Ok(2);
            };
            let word = script.instruction(address)?.header;
            if (word >> 28) & 7 == u32::from(decoded.marker_kind) {
                let value = i64::from((word >> 8) & 0xf_ffff);
                if !decoded.advance_if_lower && target_index < value {
                    *cursor = Cursor(Some(remembered));
                    return Ok(2);
                }
                if target_index == value {
                    *cursor = Cursor(Some(address));
                    return Ok(2);
                }
                remembered = address;
            }
            marker += 1;
        }
    }

    fn marker(
        &mut self,
        host: &mut dyn ScriptHost,
        index: usize,
        command: &DecodedCommand,
        origin: RequestOrigin,
    ) -> io::Result<i32> {
        let decoded = flow::command_f0(command)?;
        match decoded.mode {
            2 => {
                let (character, variant) = self.slots.get(index).map_or((0, 0), |slot| {
                    (slot.defaults.character, slot.defaults.variant)
                });
                host.request(EngineRequest::SetSchedulePercent {
                    origin,
                    character,
                    variant,
                    percent_hundredths: decoded.value,
                })?;
            }
            7 => {
                // 0x002FD2xx mode 7 sets a status bit on the slot; the bit is
                // the animation-script end sentinel the marker scan uses.
                if let Some(slot) = self.slots.get_mut(index) {
                    slot.defaults.status |= 0x20;
                }
            }
            // Every other mode falls through inert in the engine. That is a
            // decoded fact, not an omission, so it is not reported.
            _ => {}
        }
        Ok(0)
    }
}

/// CharaParaCode_034 287F00 reads the config flag CCharaPut::GetLifeFlag
/// 381480 names (GetLifeFlagState 3819E0); without one it answers 0.
fn command_14_life_flag_read(
    host: &mut dyn ScriptHost,
    operand: command_14::Operand,
) -> command_14::Operand {
    match operand {
        command_14::Operand::CharacterParameter {
            character,
            variant,
            code: 34,
        } => match host.chara_put_life_flag(character, variant) {
            Some(Some(flag)) => command_14::Operand::ConfigFlags {
                first: flag,
                count: 1,
            },
            Some(None) => command_14::Operand::Immediate { value: 0 },
            None => operand,
        },
        other => other,
    }
}

fn command_14_gap_message(decoded: &command_14::Command14, gap: &command_14::Gap) -> String {
    use command_14::{GapReason, Operand, Role};
    let role = gap.role.as_str();
    let direction = match gap.role {
        Role::Destination if gap.value.is_some() => "set",
        _ => "get",
    };
    let detail = match gap.operand {
        Operand::CharacterParameter {
            character,
            variant,
            code,
        } => format!(
            "chara para code{code:03} (pfnParamTbl entry {code}, 12-byte ptmf) {direction} for character {character} variant {variant}"
        ),
        Operand::SystemParameter { code } => format!(
            "system para code{code:03} (pfnParamTbl entry {code}) {direction} on application"
        ),
        Operand::ItemParameter { item, code } => format!(
            "item para code{code:03} (pfnParamTbl entry {code}) {direction} for item {item}"
        ),
        Operand::StandPosition {
            position,
            component,
        } => format!(
            "get abstraction stand pos number then get stand position for stand position {position}, float component {component} of the first vector, truncated by cvt.w.s"
        ),
        Operand::ScriptSlotWord { selector, index } => format!(
            "script state word for selector {selector} index {index}, which is past the two quadwords at +0x60 and +0x70 that this port models"
        ),
        Operand::Undefined { kind } | Operand::NoStore { kind } => format!(
            "operand kind {kind} has no arm in the read ladder, so the engine consumes the uninitialised stack word it never wrote"
        ),
        Operand::ConfigFlags { .. } | Operand::EventValue { .. } | Operand::Immediate { .. } => {
            "an owned operand kind".to_owned()
        }
    };
    let value = match gap.value {
        Some(value) => format!("; the value to store is {value} ({value:#010x})"),
        None => String::new(),
    };
    let effect = if gap.value.is_some() {
        "the arithmetic ran and nothing was stored"
    } else {
        "the read yielded zero and the store was skipped"
    };
    format!(
        "value operation {role} operand kind {} ({}): {detail}{value}. \
         control {:#010x}, destination word {:#010x}, source word {:#010x}; {effect}",
        gap.operand.kind(),
        match gap.reason {
            GapReason::Unowned => "no owner in this port",
            GapReason::UndefinedRead => "no arm in the engine",
            GapReason::OutsideSlotWords => "outside the modelled script state words",
        },
        decoded.control,
        decoded.destination_word,
        decoded.source_word,
    )
}

impl ScriptDefaults {
    /// A copy for the abstraction helpers, which take `&ScriptDefaults`.
    fn clone_for_abstraction(&self) -> ScriptDefaults {
        ScriptDefaults {
            status: self.status,
            character: self.character,
            variant: self.variant,
            object_name: self.object_name,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/interpreter/am06_context_transfer_tests.rs"]
mod am06_context_transfer_tests;

#[cfg(test)]
#[path = "../tests/unit/interpreter/start_character_tests.rs"]
mod start_character_tests;
