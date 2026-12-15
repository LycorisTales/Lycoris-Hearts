//! The battle AI engine: all 88 commands, shared register banks,
//! source-backed tree scheduling, and explicit bounded-execution faults.
//!
//! This owner executes authored BCB bytecode. The battle owner implements
//! [`ComThinkHost`] using its action, parameter, movement, and landscape data.
//! No action timing, missing source, or failed host query is invented here.

mod attack_select;
mod commands;
mod host;
mod landscape;
mod registers;
mod selection;

pub use commands::{RETAIL_OPCODES, retail_operand_count};
pub use host::*;
pub use landscape::{AiLandscapePoint, nearest_landscape_point};
pub use registers::{
    AiRegister, AiRegisterRef, AiSearchState, AiShelter, AiUtBank, ComThinkShared,
};

use lycoris_core::digest::Digest;
use lycoris_formats::bcb::BcbFile;
use registers::truncate_i32;
use std::{fmt, io, sync::Arc};

/// Status queries truncate the product before the integer conversion.
pub(crate) fn status_percent(fraction: f32) -> i32 {
    use crate::fall_control::ee;
    ee::cvt_w_s(ee::mul(100.0, fraction))
}

pub type AiResult<T> = Result<T, AiFault>;

// The game's traversal order: global entry, state entry, step, state body, global body.
type CurrentHandlers = (
    Option<u32>,
    Option<u32>,
    Option<u32>,
    Option<u32>,
    Option<u32>,
);

const FLOW_CHANGED: u8 = 1;
const GLOBAL_CHANGED: u8 = 2;
const ENTER_GLOBAL: u8 = 4;
const ENTER_STATE: u8 = 8;
const TACTICS_RECEIVED: u8 = 16;
const HALTED: u8 = 32;
const T_PUSHED: u8 = 64;
const GUARD: u8 = 128;
const FAKE_DEATH: u8 = 2;
const DECOY_AWARE: u8 = 4;
const COMBO_TAKEN: u8 = 8;
const UNKNOWN_AGE: f32 = f32::from_bits(0x4f00_0000);
const RAD_PER_DEG: f32 = f32::from_bits(0x3c8e_fa35);
const PI: f32 = f32::from_bits(0x4049_0fdb);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AiFaultKind {
    InvalidInstruction(String),
    UnknownOpcode(u16),
    OperandCount { expected: u8, actual: u8 },
    RegisterBounds { class: u8, index: u8 },
    InvalidFlow { global: u16, state: u16, step: u16 },
    MissingActor(u32),
    SystemError(u8),
    UnrepresentableInteger(u32),
    Host(String),
    WrongHostAnswer,
    NestedCommandSave,
    ExecutionBudget { limit: u32 },
    CallDepth { limit: u16 },
    InvalidFrameDelta(u32),
    NotInitialised,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiFault {
    pub actor: u32,
    pub pc: Option<u32>,
    pub opcode: Option<u16>,
    pub kind: AiFaultKind,
}

impl AiFault {
    fn bare(kind: AiFaultKind) -> Self {
        Self {
            actor: 0,
            pc: None,
            opcode: None,
            kind,
        }
    }
    fn context(mut self, actor: u32, pc: Option<u32>, opcode: Option<u16>) -> Self {
        self.actor = actor;
        if self.pc.is_none() {
            self.pc = pc;
        }
        if self.opcode.is_none() {
            self.opcode = opcode;
        }
        self
    }
}

impl fmt::Display for AiFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ComThink actor {:08x}", self.actor)?;
        if let Some(pc) = self.pc {
            write!(f, " at BCB+{pc:08x}")?;
        }
        if let Some(opcode) = self.opcode {
            write!(f, " opcode {opcode:04x}")?;
        }
        write!(f, ": {:?}", self.kind)
    }
}
impl std::error::Error for AiFault {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiBudget {
    pub max_commands: u32,
    pub max_call_depth: u16,
}

impl Default for AiBudget {
    fn default() -> Self {
        Self {
            max_commands: 100_000,
            max_call_depth: 32,
        }
    }
}

/// SystemError paths with a defined continuation are kept and reported.
/// Unsafe indexing or unavailable host data produces AiFault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiSystemError {
    pub code: u8,
    pub pc: u32,
    pub opcode: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiRunReport {
    pub commands: u32,
    pub blocks: u32,
    pub diagnostics: Vec<AiSystemError>,
    pub selector: Option<i32>,
}

struct Execution {
    budget: AiBudget,
    report: AiRunReport,
    depth: u16,
}

impl Execution {
    fn new(budget: AiBudget) -> Self {
        Self {
            budget,
            report: AiRunReport::default(),
            depth: 0,
        }
    }
    fn charge(&mut self) -> AiResult<()> {
        if self.report.commands >= self.budget.max_commands {
            return Err(AiFault::bare(AiFaultKind::ExecutionBudget {
                limit: self.budget.max_commands,
            }));
        }
        self.report.commands += 1;
        Ok(())
    }
    fn diagnostic(&mut self, code: u8, shared: &ComThinkShared, opcode: u16) {
        self.report.diagnostics.push(AiSystemError {
            code,
            pc: shared.command.pc,
            opcode,
        });
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AiWeakPoint {
    pub trigger: u8,
    pub reaction: u8,
    pub active: bool,
    pub ever_triggered: bool,
    pub p1: f32,
    pub p2: f32,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ComThinkEngine {
    #[serde_as(as = "crate::snapshot::Shared")]
    source: Arc<BcbFile>,
    source_digest: [u8; 32],
    actor: u32,
    initialized: bool,
    l: [AiRegister; 12],
    m: [AiRegister; 8],
    n: AiRegister,
    global: u16,
    state: u16,
    step: u16,
    retained_global: u16,
    flags: u8,
    secondary: u8,
    ut_id: Option<i32>,
    previous_target: Option<u32>,
    cure_target: Option<u32>,
    cure_ailment: u8,
    selected_bct: Option<i32>,
    elapsed: f32,
    sender_timer: f32,
    down_baseline: f32,
    last_switched: bool,
    guard_countdown: u16,
    lock: u8,
    lock_timer: f32,
    last_attack_time: f32,
    last_damage_time: f32,
    attack_age: f32,
    damage_age: f32,
    formation_damage_times: [f32; 4],
    formation_hit_kind: u8,
    formation_attacker: Option<u32>,
    auto_chain_rate: u8,
    magic_level: u8,
    decoy_countdown: u8,
    decoy_time: f32,
    weak_points: [AiWeakPoint; 4],
    last_fault: Option<AiFault>,
}

impl ComThinkEngine {
    pub fn new(source: Arc<BcbFile>, actor: u32) -> Self {
        let mut hash = Digest::new();
        hash.update(source.bytes());
        Self {
            source,
            source_digest: hash.finish(),
            actor,
            initialized: false,
            l: [AiRegister::default(); 12],
            m: [AiRegister::ZERO; 8],
            n: AiRegister::default(),
            global: u16::MAX,
            state: u16::MAX,
            step: u16::MAX,
            retained_global: u16::MAX,
            flags: GLOBAL_CHANGED | ENTER_GLOBAL | ENTER_STATE,
            secondary: 0,
            ut_id: None,
            previous_target: None,
            cure_target: None,
            cure_ailment: 0,
            selected_bct: None,
            elapsed: 0.0,
            sender_timer: -1.0,
            down_baseline: -1.0,
            last_switched: false,
            guard_countdown: 0,
            lock: 0,
            lock_timer: 0.0,
            last_attack_time: -1.0,
            last_damage_time: -1.0,
            attack_age: UNKNOWN_AGE,
            damage_age: UNKNOWN_AGE,
            formation_damage_times: [f32::MAX; 4],
            formation_hit_kind: 0,
            formation_attacker: None,
            auto_chain_rate: 0,
            magic_level: 0,
            decoy_countdown: 0,
            decoy_time: -1.0,
            weak_points: [AiWeakPoint::default(); 4],
            last_fault: None,
        }
    }

    pub fn actor(&self) -> u32 {
        self.actor
    }
    pub fn source(&self) -> &Arc<BcbFile> {
        &self.source
    }
    pub fn flow(&self) -> (u16, u16, u16) {
        (self.global, self.state, self.step)
    }
    pub fn initialized(&self) -> bool {
        self.initialized
    }
    pub fn halted(&self) -> bool {
        self.flags & HALTED != 0
    }
    pub fn lock_level(&self) -> u8 {
        self.lock
    }
    pub fn guard_mode(&self) -> bool {
        self.flags & GUARD != 0
    }
    pub fn combo_taken(&self) -> bool {
        self.secondary & COMBO_TAKEN != 0
    }
    pub fn elapsed_frames(&self) -> f32 {
        self.elapsed
    }
    pub fn cure_target(&self) -> Option<u32> {
        self.cure_target
    }
    /// Test fixture access to the cure-target handle, which the set-cure-target
    /// command sets in play.
    #[cfg(test)]
    pub(crate) fn set_cure_target(&mut self, handle: Option<u32>) {
        self.cure_target = handle;
    }
    pub fn decoy_time(&self) -> Option<f32> {
        (self.decoy_countdown > 0).then_some(self.decoy_time)
    }
    pub fn weak_points(&self) -> &[AiWeakPoint; 4] {
        &self.weak_points
    }
    pub fn local_facts(&self) -> AiLocalFacts {
        AiLocalFacts {
            cure_target: self.cure_target,
            decoy_time: self.decoy_time(),
            weak_triggers: self.weak_points.map(|point| point.trigger),
        }
    }
    pub fn register_l(&self, index: usize) -> Option<AiRegister> {
        self.l.get(index).copied()
    }
    pub fn register_m(&self, index: usize) -> Option<AiRegister> {
        self.m.get(index).copied()
    }
    pub fn timer_register(&self) -> AiRegister {
        self.n
    }
    pub fn fault(&self) -> Option<&AiFault> {
        self.last_fault.as_ref()
    }
    pub fn clear_fault(&mut self) {
        self.last_fault = None;
    }
    pub fn tactics_received(&mut self) {
        self.flags |= TACTICS_RECEIVED;
    }
    /// The control's attack-hit notification, sent for every hit that was not
    /// cleanly guarded: the next combo branch may report its attack again.
    pub fn attack_hit(&mut self) {
        self.secondary &= !COMBO_TAKEN;
    }
    pub fn set_halted(&mut self, halted: bool) {
        if halted {
            self.flags |= HALTED;
        } else {
            self.flags &= !HALTED;
        }
    }

    pub fn initialize<H: ComThinkHost>(
        &mut self,
        host: &mut H,
        shared: &mut ComThinkShared,
        budget: AiBudget,
    ) -> AiResult<AiRunReport> {
        self.check_fault()?;
        host.publish_ai_state(self.actor, self.local_facts());
        if self.initialized {
            return Ok(AiRunReport::default());
        }
        self.l.fill(AiRegister::ZERO);
        let me = self.self_character(host)?;
        self.last_switched = me.switched;
        self.last_attack_time = me.last_attack.map_or(-1.0, |info| info.time);
        self.last_damage_time = me.last_damage.map_or(-1.0, |info| info.time);
        self.emit(host, AiAction::SuitableDistance(50.0))?;
        self.initialized = true;
        let mut execution = Execution::new(budget);
        let result = self.run_block(self.source.root.init, host, shared, &mut execution);
        self.finish_run(result, execution)
    }

    /// File zero is a selector: only the root-every-frame block is run once.
    /// The owning control plugin loads the returned positive file number.
    pub fn select<H: ComThinkHost>(
        &mut self,
        host: &mut H,
        shared: &mut ComThinkShared,
        budget: AiBudget,
    ) -> AiResult<AiRunReport> {
        self.check_fault()?;
        self.selected_bct = None;
        let mut execution = Execution::new(budget);
        let result = self.run_block(self.source.root.every_frame, host, shared, &mut execution);
        execution.report.selector = self.selected_bct;
        self.finish_run(result, execution)
    }

    pub fn process<H: ComThinkHost>(
        &mut self,
        host: &mut H,
        shared: &mut ComThinkShared,
        dt_frames: f32,
        budget: AiBudget,
    ) -> AiResult<AiRunReport> {
        self.check_fault()?;
        if !self.initialized {
            return Err(AiFault::bare(AiFaultKind::NotInitialised).context(self.actor, None, None));
        }
        if !dt_frames.is_finite() || dt_frames < 0.0 {
            return Err(
                AiFault::bare(AiFaultKind::InvalidFrameDelta(dt_frames.to_bits()))
                    .context(self.actor, None, None),
            );
        }
        if self.halted() {
            return Ok(AiRunReport::default());
        }
        let mut execution = Execution::new(budget);
        let result = self.process_frame(host, shared, dt_frames, &mut execution);
        self.finish_run(result, execution)
    }

    pub fn execute_block<H: ComThinkHost>(
        &mut self,
        offset: u32,
        host: &mut H,
        shared: &mut ComThinkShared,
        budget: AiBudget,
    ) -> AiResult<AiRunReport> {
        self.check_fault()?;
        let mut execution = Execution::new(budget);
        let result = self.run_block(Some(offset), host, shared, &mut execution);
        self.finish_run(result, execution)
    }

    /// Clears the engine's think state. A halt invokes this synchronously on
    /// either aggregate halt transition, passing false even during a grab.
    pub fn clear_control<H: ComThinkHost>(
        &mut self,
        sucking: bool,
        host: &mut H,
        shared: &mut ComThinkShared,
        budget: AiBudget,
    ) -> AiResult<AiRunReport> {
        self.check_fault()?;
        host.publish_ai_state(self.actor, self.local_facts());
        let mut execution = Execution::new(budget);
        let result = self.clear_full(sucking, host, shared, &mut execution);
        self.finish_run(result, execution)
    }

    pub fn combo_branch<H: ComThinkHost>(&mut self, host: &mut H) -> AiResult<bool> {
        self.check_fault()?;
        host.publish_ai_state(self.actor, self.local_facts());
        if host.random().draw_modulo(100) < u32::from(self.auto_chain_rate) {
            let target = self.self_character(host)?.target;
            self.emit(host, AiAction::Attack { id: -1, target })?;
            self.auto_chain_rate = 0;
            self.secondary |= COMBO_TAKEN;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn check_fault(&self) -> AiResult<()> {
        self.last_fault.clone().map_or(Ok(()), Err)
    }
    fn finish_run(&mut self, result: AiResult<()>, execution: Execution) -> AiResult<AiRunReport> {
        match result {
            Ok(()) => Ok(execution.report),
            Err(fault) => {
                let fault = fault.context(self.actor, None, None);
                self.last_fault = Some(fault.clone());
                Err(fault)
            }
        }
    }

    fn self_character<H: ComThinkHost>(&self, host: &H) -> AiResult<AiCharacter> {
        host.character(self.actor)
            .ok_or_else(|| AiFault::bare(AiFaultKind::MissingActor(self.actor)))
    }
    fn emit<H: ComThinkHost>(&self, host: &mut H, action: AiAction) -> AiResult<i32> {
        host.action(self.actor, action)
            .map_err(|error| AiFault::bare(AiFaultKind::Host(error.to_string())))
    }
    fn query<H: ComThinkHost>(&self, host: &mut H, query: AiHostQuery) -> AiResult<AiHostAnswer> {
        host.query(self.actor, query)
            .map_err(|error| AiFault::bare(AiFaultKind::Host(error.to_string())))
    }
    fn boolean_query<H: ComThinkHost>(&self, host: &mut H, query: AiHostQuery) -> AiResult<bool> {
        match self.query(host, query)? {
            AiHostAnswer::Boolean(value) => Ok(value),
            _ => Err(AiFault::bare(AiFaultKind::WrongHostAnswer)),
        }
    }

    fn run_block<H: ComThinkHost>(
        &mut self,
        offset: Option<u32>,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        let Some(mut pc) = offset else {
            return Ok(());
        };
        if execution.depth >= execution.budget.max_call_depth {
            return Err(AiFault::bare(AiFaultKind::CallDepth {
                limit: execution.budget.max_call_depth,
            }));
        }
        execution.depth += 1;
        execution.report.blocks += 1;
        let result = (|| {
            loop {
                host.publish_ai_state(self.actor, self.local_facts());
                execution
                    .charge()
                    .map_err(|fault| fault.context(self.actor, Some(pc), None))?;
                let source = Arc::clone(&self.source);
                let command = source.decode_instruction(pc).map_err(|error| {
                    AiFault::bare(AiFaultKind::InvalidInstruction(error.to_string())).context(
                        self.actor,
                        Some(pc),
                        None,
                    )
                })?;
                shared.command = registers::AiCommandState {
                    pc,
                    flags: command.flags,
                    retcode: 0,
                };
                let next = self
                    .command(&command, host, shared, execution)
                    .map_err(|fault| fault.context(self.actor, Some(pc), Some(command.opcode)))?;
                match next {
                    CommandFlow::Continue => pc = command.next,
                    CommandFlow::Jump(target) => {
                        shared.command.retcode = 1;
                        pc = target;
                    }
                    CommandFlow::Yield => {
                        shared.command.retcode = 2;
                        return Ok(());
                    }
                }
            }
        })();
        execution.depth -= 1;
        result
    }

    fn subroutine<H: ComThinkHost>(
        &mut self,
        offset: Option<u32>,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        shared.save_command()?;
        let result = self.run_block(offset, host, shared, execution);
        shared.restore_command();
        result
    }

    fn process_frame<H: ComThinkHost>(
        &mut self,
        host: &mut H,
        shared: &mut ComThinkShared,
        dt: f32,
        execution: &mut Execution,
    ) -> AiResult<()> {
        host.publish_ai_state(self.actor, self.local_facts());
        if self.sender_timer >= 0.0 {
            self.sender_timer += dt;
        }
        let mut me = self.self_character(host)?;
        if me.sucking || me.status == 0 {
            self.clear_full(me.sucking, host, shared, execution)?;
            return Ok(());
        }
        self.check_weak_points(host, shared, execution)?;
        me = self.self_character(host)?;
        if let Some(info) = me.last_attack
            && info.time >= 0.0
            && info.time != self.last_attack_time
        {
            self.last_attack_time = info.time;
            self.attack_age = 0.0;
        }
        if let Some(info) = me.last_damage
            && info.time >= 0.0
            && info.time != self.last_damage_time
        {
            self.last_damage_time = info.time;
            self.damage_age = 0.0;
        }
        self.track_formation_hits(host, &me)?;
        self.flags &= !FLOW_CHANGED;
        if self.lock < 3 {
            self.run_events(host, shared, execution)?;
        }
        if self.lock < 2 {
            if self.flags & GLOBAL_CHANGED != 0 {
                self.flags &= !GLOBAL_CHANGED;
                self.run_block(self.source.root.on_global_change, host, shared, execution)?;
                if self.global == u16::MAX {
                    self.global = 0;
                    self.state = 0;
                    self.step = 0;
                }
                self.flags &= !FLOW_CHANGED;
            }
            let (global_enter, state_enter, step, state_every, global_every) =
                self.current_handlers()?;
            if self.flags & ENTER_GLOBAL != 0 {
                self.flags &= !ENTER_GLOBAL;
                if self.retained_global == u16::MAX || self.retained_global != self.global {
                    self.set_weak_point(0, 0, 0.0, 0.0)?;
                    self.magic_level = 0;
                    self.run_block(global_enter, host, shared, execution)?;
                }
            }
            // The status test is status != 10 then status == 9, a pair that
            // cannot skip the body for any status. Keep that executable
            // behavior, including for status 9/10, rather than its inferred intent.
            if self.flags & FLOW_CHANGED == 0 {
                if self.lock == 0 {
                    if self.flags & ENTER_STATE != 0 {
                        self.flags &= !ENTER_STATE;
                        self.run_block(state_enter, host, shared, execution)?;
                    }
                    if self.flags & FLOW_CHANGED == 0 {
                        self.run_block(step, host, shared, execution)?;
                    }
                }
                if self.flags & FLOW_CHANGED == 0 {
                    self.run_block(state_every, host, shared, execution)?;
                    // There is no flow check after the state's every-frame block.
                    self.run_block(global_every, host, shared, execution)?;
                }
            }
            self.run_block(self.source.root.every_frame, host, shared, execution)?;
        }
        // The installed navigator runs before guard refresh.
        host.process_navigator(self.actor)
            .map_err(|error| AiFault::bare(AiFaultKind::Host(error.to_string())))?;
        if self.guard_countdown > 0 {
            self.guard_countdown -= 1;
            if self.guard_countdown == 0 {
                if self.secondary & 1 != 0 {
                    self.flags |= GUARD;
                } else {
                    self.flags &= !GUARD;
                }
            }
        }
        if self.guard_mode() {
            self.emit(host, AiAction::Guard { direction: 0 })?;
        }
        if self.lock_timer > 0.0 {
            self.lock_timer -= dt;
            if self.lock_timer <= 0.0 {
                self.lock = 0;
            }
        }
        if self.lock == 0 {
            if self.n.kind == 2 {
                execution.diagnostic(13, shared, 0xffff);
                self.n = AiRegister::float(0.0);
            }
            self.n = AiRegister::float(self.n.as_float() - dt);
        }
        if self.decoy_countdown > 0 {
            self.decoy_countdown -= 1;
            if self.decoy_countdown == 0 {
                self.decoy_time = -1.0;
            }
        }
        if self.damage_age == 0.0 {
            self.secondary &= !FAKE_DEATH;
        }
        if self.attack_age < UNKNOWN_AGE {
            self.attack_age += dt;
        }
        if self.damage_age < UNKNOWN_AGE {
            self.damage_age += dt;
        }
        self.elapsed += dt;
        self.previous_target = self.self_character(host)?.target;
        Ok(())
    }

    fn current_handlers(&self) -> AiResult<CurrentHandlers> {
        let invalid = || {
            AiFault::bare(AiFaultKind::InvalidFlow {
                global: self.global,
                state: self.state,
                step: self.step,
            })
        };
        let global = self
            .source
            .globals()
            .get(usize::from(self.global))
            .ok_or_else(invalid)?;
        let state = global
            .states()
            .get(usize::from(self.state))
            .ok_or_else(invalid)?;
        let step = state
            .steps()
            .get(usize::from(self.step))
            .copied()
            .ok_or_else(invalid)?;
        Ok((
            global.on_enter,
            state.on_enter,
            step,
            state.every_frame,
            global.every_frame,
        ))
    }

    fn run_events<H: ComThinkHost>(
        &mut self,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        let mut me = self.self_character(host)?;
        if (self.damage_age == 0.0 || self.formation_hit_kind != 0)
            && let Some(info) = me.last_damage
        {
            self.write_ad_results(info, true, &me, host, shared, true)?;
            self.run_block(self.source.events[5], host, shared, execution)?;
        }
        me = self.self_character(host)?;
        if me.status == 10 {
            if self.secondary & FAKE_DEATH == 0 && self.source.events[3].is_some() {
                if self.down_baseline < 0.0 {
                    self.down_baseline = me.down_count;
                }
                shared.t[0].set_register(AiRegister::float(me.down_count - self.down_baseline));
                self.run_block(self.source.events[3], host, shared, execution)?;
            }
        } else {
            self.down_baseline = -1.0;
        }
        me = self.self_character(host)?;
        let target_changed = self.previous_target.is_some() && self.previous_target != me.target;
        let invalid_target = me.target.is_some_and(|handle| {
            !host
                .character(handle)
                .is_some_and(|target| target.can_think_target(true))
        });
        if target_changed || invalid_target {
            self.run_block(self.source.events[0], host, shared, execution)?;
            self.emit(host, AiAction::SetTarget(None))?;
        }
        // The engine's flag bit 0x10 is set synchronously. A host callback in
        // an earlier event may set it while Rust has lent out this VM; collect
        // it at the game's test point, rather than after the process step.
        if host
            .take_tactics_received(self.actor)
            .map_err(|error| AiFault::bare(AiFaultKind::Host(error.to_string())))?
        {
            self.tactics_received();
        }
        if self.flags & TACTICS_RECEIVED != 0 {
            self.flags &= !TACTICS_RECEIVED;
            me = self.self_character(host)?;
            shared.t[0].set_register(AiRegister::integer(
                me.tactics.map_or(0, |tactics| i32::from(tactics.id)),
            ));
            self.run_block(self.source.events[1], host, shared, execution)?;
        }
        me = self.self_character(host)?;
        if me.switched != self.last_switched {
            self.last_switched = me.switched;
            shared.t[0].set_register(AiRegister::integer(1));
            self.run_block(self.source.events[2], host, shared, execution)?;
        }
        Ok(())
    }

    fn track_formation_hits<H: ComThinkHost>(
        &mut self,
        host: &H,
        me: &AiCharacter,
    ) -> AiResult<()> {
        self.formation_hit_kind = 0;
        self.formation_attacker = None;
        if me.active_formation == 0 {
            self.formation_damage_times = [f32::MAX; 4];
            return Ok(());
        }
        for member in host
            .characters()
            .into_iter()
            .filter(|c| c.handle != me.handle && c.team == me.team && c.formation_member)
        {
            if let Some(info) = member.last_damage {
                let at = usize::from(member.formation_position);
                let seen = self.formation_damage_times.get_mut(at).ok_or_else(|| {
                    AiFault::bare(AiFaultKind::Host(
                        "formation member position exceeds the four formation slots".into(),
                    ))
                })?;
                if *seen != f32::MAX && *seen < info.time {
                    self.formation_hit_kind = info.kind;
                    self.formation_attacker = info.other;
                }
                *seen = info.time;
            }
        }
        Ok(())
    }

    fn close_process<H: ComThinkHost>(
        &mut self,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        if self.global == u16::MAX {
            return Ok(());
        }
        let offset = self
            .source
            .globals()
            .get(usize::from(self.global))
            .and_then(|g| g.states().get(usize::from(self.state)))
            .map(|s| s.on_exit)
            .ok_or_else(|| {
                AiFault::bare(AiFaultKind::InvalidFlow {
                    global: self.global,
                    state: self.state,
                    step: self.step,
                })
            })?;
        self.subroutine(offset, host, shared, execution)?;
        self.set_guard(false);
        if self.lock_timer > 0.0 {
            self.lock_timer = 0.0;
            self.lock = 0;
        }
        Ok(())
    }

    fn clear<H: ComThinkHost>(
        &mut self,
        keep_global: bool,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        self.close_process(host, shared, execution)?;
        if keep_global {
            if self.global != u16::MAX {
                self.retained_global = self.global;
            }
        } else {
            self.retained_global = u16::MAX;
        }
        self.global = u16::MAX;
        self.state = u16::MAX;
        self.step = u16::MAX;
        self.lock = 0;
        self.lock_timer = 0.0;
        self.decoy_countdown = 0;
        self.decoy_time = -1.0;
        self.auto_chain_rate = 0;
        self.flags |= GLOBAL_CHANGED | ENTER_GLOBAL | ENTER_STATE;
        self.secondary &= !FAKE_DEATH;
        self.formation_hit_kind = 0;
        self.formation_attacker = None;
        self.m.fill(AiRegister::ZERO);
        Ok(())
    }

    fn clear_full<H: ComThinkHost>(
        &mut self,
        sucking: bool,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        self.close_process(host, shared, execution)?;
        if !sucking {
            self.emit(host, AiAction::SetTarget(None))?;
        }
        self.previous_target = None;
        self.cure_target = None;
        self.cure_ailment = 0;
        if !sucking {
            self.emit(host, AiAction::StopAllMove)?;
        }
        self.set_weak_point(0, 0, 0.0, 0.0)?;
        self.flags &= !GUARD;
        self.guard_countdown = 0;
        self.magic_level = 0;
        let me = self.self_character(host)?;
        if let Some(info) = me.last_attack {
            self.last_attack_time = info.time;
        }
        if let Some(info) = me.last_damage {
            self.last_damage_time = info.time;
        }
        self.attack_age = UNKNOWN_AGE;
        self.damage_age = UNKNOWN_AGE;
        self.sender_timer = -1.0;
        self.formation_damage_times = [f32::MAX; 4];
        self.clear(false, host, shared, execution)
    }

    fn set_guard(&mut self, on: bool) {
        // Repeated requests neither restart release nor cancel a pending
        // release when guard is already on.
        if on == self.guard_mode() || (self.guard_countdown > 0 && on == (self.secondary & 1 != 0))
        {
            return;
        }
        if on {
            self.flags |= GUARD;
            self.guard_countdown = 0;
        } else {
            self.guard_countdown = 3;
            self.secondary &= !1;
        }
    }

    fn set_weak_point(&mut self, trigger: u8, reaction: u8, p1: f32, p2: f32) -> AiResult<()> {
        if trigger >= 5 || reaction >= 4 {
            return Err(AiFault::bare(AiFaultKind::SystemError(7)));
        }
        if trigger == 0 {
            // The game clears trigger/active, retaining reaction, parameters,
            // and the ever-triggered byte until the slot is assigned again.
            for point in &mut self.weak_points {
                point.trigger = 0;
                point.active = false;
            }
            self.secondary &= !DECOY_AWARE;
        } else if let Some(slot) = self.weak_points.iter_mut().find(|point| point.trigger == 0) {
            *slot = AiWeakPoint {
                trigger,
                reaction,
                active: false,
                ever_triggered: false,
                p1,
                p2,
            };
        }
        // Setting a weak point has a defined return with all four slots full.
        Ok(())
    }

    pub fn retained_bytes(&self) -> usize {
        self.source.bytes().len()
            + self.last_fault.as_ref().map_or(0, |f| match &f.kind {
                AiFaultKind::InvalidInstruction(text) | AiFaultKind::Host(text) => text.capacity(),
                _ => 0,
            })
    }
    pub fn fold_digest(&self, mut fold: impl FnMut(u32)) {
        for bytes in self.source_digest.as_chunks::<4>().0 {
            fold(u32::from_le_bytes(*bytes));
        }
        fold(self.actor);
        fold(u32::from(self.initialized));
        for register in self.l.iter().chain(&self.m).chain(std::iter::once(&self.n)) {
            fold(register.bits);
            fold(u32::from(register.kind));
        }
        fold(u32::from(self.global));
        fold(u32::from(self.state));
        fold(u32::from(self.step));
        fold(u32::from(self.retained_global));
        fold(u32::from(self.flags));
        fold(u32::from(self.secondary));
        fold(self.ut_id.unwrap_or(-1) as u32);
        fold(self.previous_target.unwrap_or(u32::MAX));
        fold(self.cure_target.unwrap_or(u32::MAX));
        fold(u32::from(self.cure_ailment));
        fold(self.selected_bct.unwrap_or(-1) as u32);
        for value in [
            self.elapsed,
            self.sender_timer,
            self.down_baseline,
            self.lock_timer,
            self.last_attack_time,
            self.last_damage_time,
            self.attack_age,
            self.damage_age,
            self.decoy_time,
        ] {
            fold(value.to_bits());
        }
        for value in self.formation_damage_times {
            fold(value.to_bits());
        }
        fold(u32::from(self.last_switched));
        fold(u32::from(self.guard_countdown));
        fold(u32::from(self.lock));
        fold(u32::from(self.formation_hit_kind));
        fold(self.formation_attacker.unwrap_or(u32::MAX));
        fold(u32::from(self.auto_chain_rate));
        fold(u32::from(self.magic_level));
        fold(u32::from(self.decoy_countdown));
        for point in self.weak_points {
            fold(u32::from(point.trigger));
            fold(u32::from(point.reaction));
            fold(u32::from(point.active));
            fold(u32::from(point.ever_triggered));
            fold(point.p1.to_bits());
            fold(point.p2.to_bits());
        }
        if let Some(fault) = &self.last_fault {
            fold(1);
            fold(fault.actor);
            fold(fault.pc.unwrap_or(u32::MAX));
            fold(u32::from(fault.opcode.unwrap_or(u16::MAX)));
            let text = format!("{:?}", fault.kind);
            fold(text.len() as u32);
            for byte in text.bytes() {
                fold(u32::from(byte));
            }
        } else {
            fold(0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum CommandFlow {
    Continue,
    Jump(u32),
    Yield,
}

impl From<AiFault> for io::Error {
    fn from(fault: AiFault) -> Self {
        io::Error::other(fault)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/ai.rs"]
mod tests;
