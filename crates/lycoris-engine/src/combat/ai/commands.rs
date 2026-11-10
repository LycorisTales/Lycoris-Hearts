use super::*;
use lycoris_formats::bcb::BcbInstruction;

const TACTICS_CONVERSION: [i8; 31] = [
    0, 3, 1, 2, 4, 5, 6, 0, 7, 0, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
    -1, -1, -1, -1, -1,
];
const ACTION_CLASSES: [i32; 22] = [
    1, 1, 1, 6, 7, 2, 3, 5, 4, 4, 0, 0, 9, 6, 7, 6, 7, 6, 9, 9, 8, 1,
];

/// Every retail table entry is deliberately enumerated. DEBUG/F000 entries
/// and unknown table indices are faults, never Nop aliases.
pub const RETAIL_OPCODES: [u16; 88] = [
    0x0000, 0x0001, 0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x0008, 0x0009, 0x000a, 0x000b,
    0x000c, 0x000d, 0x000e, 0x000f, 0x0010, 0x0011, 0x0012, 0x0013, 0x0014, 0x0015, 0x0016, 0x1000,
    0x1001, 0x1002, 0x1003, 0x1004, 0x1005, 0x1006, 0x1007, 0x1008, 0x1009, 0x100a, 0x100b, 0x2000,
    0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x200b, 0x200c,
    0x200d, 0x200e, 0x200f, 0x2010, 0x2011, 0x2012, 0x2013, 0x2014, 0x2015, 0x2016, 0x2017, 0x2018,
    0x2019, 0x201a, 0x201b, 0x201c, 0x201d, 0x201e, 0x201f, 0x2020, 0x2021, 0x2022, 0x2023, 0x2024,
    0x2025, 0x2026, 0x2027, 0x2028, 0x2029, 0x202a, 0x202b, 0x202c, 0x202d, 0x3000, 0x3001, 0x3002,
    0x3003, 0xe000, 0xe001, 0xe002,
];

pub fn retail_operand_count(opcode: u16) -> Option<u8> {
    Some(match opcode {
        0x0000..=0x0002
        | 0x0009..=0x000c
        | 0x0010..=0x0011
        | 0x0015..=0x0016
        | 0x2000
        | 0x2007..=0x2009
        | 0x2010..=0x2012
        | 0x2028
        | 0x3001..=0x3003
        | 0xe000 => 0,
        0x0003..=0x0004
        | 0x0007..=0x0008
        | 0x000d
        | 0x000f
        | 0x0012..=0x0014
        | 0x100a
        | 0x200a..=0x200f
        | 0x2014..=0x2015
        | 0x2017..=0x201e
        | 0x2020
        | 0x2022..=0x2025
        | 0x2027
        | 0x2029..=0x202a
        | 0x202c..=0x202d
        | 0x3000 => 1,
        0x0006
        | 0x000e
        | 0x1000..=0x1006
        | 0x1009
        | 0x100b
        | 0x2005..=0x2006
        | 0x2016
        | 0x202b
        | 0xe001..=0xe002 => 2,
        0x0005 | 0x1007..=0x1008 | 0x2003 | 0x2013 | 0x201f | 0x2021 => 3,
        0x2004 | 0x2026 => 4,
        0x2001..=0x2002 => 5,
        _ => return None,
    })
}

fn word(command: &BcbInstruction<'_>, index: usize) -> AiResult<u32> {
    command
        .operand(index)
        .map_err(|error| AiFault::bare(AiFaultKind::InvalidInstruction(error.to_string())))
}

impl ComThinkEngine {
    fn int<H: ComThinkHost>(
        &self,
        command: &BcbInstruction<'_>,
        index: usize,
        bit: u8,
        host: &H,
        shared: &ComThinkShared,
    ) -> AiResult<i32> {
        self.number(
            shared,
            host,
            word(command, index)?,
            command.flags,
            Some(bit),
            false,
        )?
        .as_integer()
    }
    fn float<H: ComThinkHost>(
        &self,
        command: &BcbInstruction<'_>,
        index: usize,
        bit: u8,
        host: &H,
        shared: &ComThinkShared,
    ) -> AiResult<f32> {
        let value = self
            .number(
                shared,
                host,
                word(command, index)?,
                command.flags,
                Some(bit),
                false,
            )?
            .as_float();
        if !value.is_finite() {
            return Err(AiFault::bare(AiFaultKind::Host(
                "non-finite ComThink numeric operand".into(),
            )));
        }
        Ok(value)
    }

    pub(super) fn resolve_character<H: ComThinkHost>(
        &self,
        id: i32,
        host: &H,
    ) -> AiResult<Option<AiCharacter>> {
        let handle = match id {
            0 => host.globals().hero,
            -1 => None,
            -2 => Some(self.actor),
            -3 => self.self_character(host)?.target,
            -4 => self.cure_target,
            -5 => {
                let me = self.self_character(host)?;
                if me.team == 0xf {
                    Some(self.actor)
                } else {
                    host.characters()
                        .into_iter()
                        .find(|c| c.team == me.team && c.leader)
                        .map(|c| c.handle)
                }
            }
            _ => Some(id as u32),
        };
        Ok(handle.and_then(|handle| host.character(handle)))
    }

    fn character_operand<H: ComThinkHost>(
        &self,
        command: &BcbInstruction<'_>,
        index: usize,
        bit: u8,
        host: &H,
        shared: &ComThinkShared,
    ) -> AiResult<Option<AiCharacter>> {
        self.resolve_character(self.int(command, index, bit, host, shared)?, host)
    }

    fn missing(execution: &mut Execution, shared: &ComThinkShared, opcode: u16) {
        execution.diagnostic(1, shared, opcode);
    }

    pub(super) fn command<H: ComThinkHost>(
        &mut self,
        command: &BcbInstruction<'_>,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<CommandFlow> {
        let opcode = command.opcode;
        let expected = retail_operand_count(opcode)
            .ok_or_else(|| AiFault::bare(AiFaultKind::UnknownOpcode(opcode)))?;
        if command.operand_count != expected {
            return Err(AiFault::bare(AiFaultKind::OperandCount {
                expected,
                actual: command.operand_count,
            }));
        }
        match opcode {
            0x0000 => return Ok(CommandFlow::Yield),
            0x0001 => {
                self.clear(true, host, shared, execution)?;
                self.emit(host, AiAction::StopAllMove)?;
                return Ok(CommandFlow::Yield);
            }
            0x0002 => {
                self.step = self.step.wrapping_add(1);
                return Ok(CommandFlow::Yield);
            }
            0x0003 => {
                self.step = word(command, 0)? as u16;
                return Ok(CommandFlow::Yield);
            }
            0x0004 => {
                let packed = word(command, 0)?;
                self.change_global(
                    packed as u16,
                    (packed >> 16) as u16,
                    host,
                    shared,
                    execution,
                )?;
                return Ok(CommandFlow::Yield);
            }
            0x0005 => {
                let offset = self.int(command, 1, 0, host, shared)?;
                let mut global = (word(command, 0)? as i32).wrapping_add(offset);
                let mut state = self.int(command, 2, 2, host, shared)?;
                // USA Command_ChangeGlobalByNumber 0x3D9B40 clamps both numbers
                // itself: 0x3D9B98..3D9BD0 global < 0 -> SystemError(0), 0;
                // count - 1 < global -> SystemError(0), count - 1; and
                // 0x3D9BF8..3D9C30 the same for the state against the clamped
                // global's state count. The two empty-table refusals below are
                // stand-ins: retail's count - 1 = -1 becomes record 0xFFFF,
                // which is memory outside the AI file.
                let ng = self.source.globals().len();
                if ng == 0 {
                    return Err(AiFault::bare(AiFaultKind::InvalidFlow {
                        global: 0,
                        state: 0,
                        step: 0,
                    }));
                }
                if global < 0 || global as usize >= ng {
                    execution.diagnostic(0, shared, opcode);
                    global = global.clamp(0, ng as i32 - 1);
                }
                let ns = self.source.globals()[global as usize].states().len();
                if ns == 0 {
                    return Err(AiFault::bare(AiFaultKind::InvalidFlow {
                        global: global as u16,
                        state: 0,
                        step: 0,
                    }));
                }
                if state < 0 || state as usize >= ns {
                    execution.diagnostic(0, shared, opcode);
                    state = state.clamp(0, ns as i32 - 1);
                }
                self.change_global(global as u16, state as u16, host, shared, execution)?;
                return Ok(CommandFlow::Yield);
            }
            0x0006 => {
                let low = word(command, 0)?;
                let high = word(command, 1)?;
                shared.r[0] = AiRegister::integer(
                    low.wrapping_add(host.random().draw_modulo(high.wrapping_sub(low))) as i32,
                );
            }
            0x0007 => {
                let index = self.int(command, 0, 0, host, shared)?;
                if !(0..256).contains(&index) {
                    execution.diagnostic(4, shared, opcode);
                    shared.r[0] = AiRegister::ZERO;
                } else {
                    shared.r[0] = AiRegister::integer(
                        host.event_value(index as u8)
                            .map_err(|e| AiFault::bare(AiFaultKind::Host(e.to_string())))?,
                    );
                }
            }
            0x0008 => {
                let index = self.int(command, 0, 0, host, shared)?;
                if !(0..0x2000).contains(&index) {
                    execution.diagnostic(4, shared, opcode);
                    shared.r[0] = AiRegister::ZERO;
                } else {
                    shared.r[0] = AiRegister::integer(i32::from(
                        host.event_flag(index as u16)
                            .map_err(|e| AiFault::bare(AiFaultKind::Host(e.to_string())))?,
                    ));
                }
            }
            0x0009 => shared.r[0] = AiRegister::integer(i32::from(host.globals().battle_script)),
            0x000a => self.count_results(host.globals().battle_frames, shared)?,
            0x000b => self.count_results(self.elapsed, shared)?,
            0x000c => {
                let time = host.globals().radiata_clock;
                for (at, value) in [
                    time / 5_184_000,
                    time % 5_184_000 / 216_000,
                    time % 216_000 / 3600,
                    time % 3600 / 60,
                ]
                .into_iter()
                .enumerate()
                {
                    shared.r[at] = AiRegister::integer(value as i32);
                }
            }
            0x000d => {
                let mut number = self.int(command, 0, 0, host, shared)?;
                if number <= 0 {
                    execution.diagnostic(0, shared, opcode);
                    number = 1;
                }
                self.selected_bct = Some(number);
                return Ok(CommandFlow::Yield);
            }
            0x000e => {
                let packed = word(command, 0)?;
                let g = packed as u16;
                let s = (packed >> 16) as u16;
                let p = word(command, 1)? as u16;
                let equal = g == self.global
                    && (s == u16::MAX || s == self.state)
                    && (p == u16::MAX || p == self.step);
                shared.r[0] = AiRegister::integer(i32::from(equal));
            }
            0x000f => {
                let duration = self.int(command, 0, 0, host, shared)?;
                if duration < 0 {
                    execution.diagnostic(0, shared, opcode);
                } else if duration == 0 {
                    self.lock = 0;
                    self.lock_timer = 0.0;
                } else {
                    self.lock = (command.flags >> 2) as u8;
                    if self.lock != 0 {
                        self.lock_timer = duration as f32;
                    }
                }
            }
            0x0010 => {
                shared.push_t();
                self.flags |= T_PUSHED;
            }
            0x0011 => {
                if self.flags & T_PUSHED == 0 {
                    execution.diagnostic(10, shared, opcode);
                } else {
                    shared.pop_t();
                    self.flags &= !T_PUSHED;
                }
            }
            0x0012 => {
                let id = self.int(command, 0, 0, host, shared)?;
                let team = self.self_character(host)?.team;
                if team == 0xf {
                    execution.diagnostic(9, shared, opcode);
                } else {
                    self.ut_id = Some(id);
                    if !shared
                        .ut
                        .iter()
                        .any(|bank| bank.team == team && bank.id == id)
                    {
                        if shared.ut.len() >= 2 {
                            execution.diagnostic(12, shared, opcode);
                        } else {
                            shared.ut.push(AiUtBank {
                                team,
                                id,
                                registers: [AiRegister::ZERO; 8],
                            });
                        }
                    }
                }
            }
            0x0013 => {
                let script_id = self.int(command, 0, 0, host, shared)?;
                let id = self.concrete_attack(script_id, false, host, shared, execution, opcode)?;
                shared.r[0] = AiRegister::integer(if id == i32::MAX { 0 } else { id });
                shared.r[1] = AiRegister::integer(i32::from(id != i32::MAX));
            }
            0x0014 => {
                let id = self.int(command, 0, 0, host, shared)?;
                let result = TACTICS_CONVERSION
                    .get(id as usize)
                    .ok_or_else(|| AiFault::bare(AiFaultKind::SystemError(7)))?;
                shared.r[0] = AiRegister::integer(i32::from(*result));
            }
            0x0015 => {
                let offset = self.source.events[6];
                self.subroutine(offset, host, shared, execution)?;
                if offset.is_some() {
                    self.sender_timer = 0.0;
                }
                shared.r[0] =
                    AiRegister::integer(i32::from(self.self_character(host)?.tactics_starting));
            }
            0x0016 => {
                shared.pending_formation = -1;
                self.subroutine(self.source.events[7], host, shared, execution)?;
                if shared.pending_formation >= 0 {
                    self.emit(
                        host,
                        AiAction::StartFormation {
                            id: shared.pending_formation as u16,
                        },
                    )?;
                    shared.pending_formation = -1;
                }
                shared.r[0] = AiRegister::integer(i32::from(
                    self.self_character(host)?.active_formation != 0,
                ));
            }
            0x1000 => {
                let source = self.number(
                    shared,
                    host,
                    word(command, 1)?,
                    command.flags,
                    Some(0),
                    true,
                )?;
                self.write(
                    shared,
                    host,
                    word(command, 0)?,
                    AiRegister {
                        kind: u8::from(source.kind == 1),
                        ..source
                    },
                )?;
            }
            0x1001..=0x1004 => self.arithmetic(command, host, shared, execution)?,
            0x1005..=0x1006 => self.bitwise(command, host, shared)?,
            0x1007 => {
                let a = self.number(shared, host, word(command, 1)?, command.flags, None, true)?;
                let b = self.number(
                    shared,
                    host,
                    word(command, 2)?,
                    command.flags,
                    Some(0),
                    true,
                )?;
                let operator = (word(command, 0)? >> 24) as u8;
                let result = if a.kind == 1 || b.kind == 1 {
                    compare(a.as_float(), b.as_float(), operator)?
                } else {
                    compare(a.bits as i32, b.bits as i32, operator)?
                };
                self.write(
                    shared,
                    host,
                    word(command, 0)?,
                    AiRegister::integer(i32::from(result)),
                )?;
            }
            0x1008 => {
                for index in 0..3 {
                    shared.vector[index] =
                        self.float(command, index, (2 * index) as u8, host, shared)?;
                }
                shared.vector[3] = 1.0;
            }
            0x1009 => {
                let condition = self.int(command, 1, 0, host, shared)? != 0;
                if condition != (command.flags & 4 != 0) {
                    return Ok(CommandFlow::Jump(word(command, 0)?));
                }
            }
            0x100a => {
                shared.r[0] = AiRegister::float(self.float(command, 0, 0, host, shared)?.abs())
            }
            0x100b => {
                let first = self.float(command, 0, 0, host, shared)?;
                let second = self.float(command, 1, 2, host, shared)?;
                let difference = angle_difference(second * RAD_PER_DEG, first * RAD_PER_DEG);
                shared.r[0] = AiRegister::float((180.0 * difference.abs()) / PI);
                shared.r[1] = AiRegister::float((180.0 * difference) / PI);
            }
            0x2000 => {
                self.emit(host, AiAction::StopAllMove)?;
            }
            0x2001..=0x2004 => self.move_command(command, host, shared, execution)?,
            0x2005 => self.attack_command(command, host, shared, execution)?,
            0x2006 => {
                let angle = self.float(command, 0, 0, host, shared)? * RAD_PER_DEG;
                let target = self.character_operand(command, 1, 2, host, shared)?;
                self.emit(host, AiAction::StopMove)?;
                if let Some(target) = target {
                    self.emit(
                        host,
                        AiAction::RotateToCharacter {
                            target: target.handle,
                            angle,
                        },
                    )?;
                } else {
                    self.emit(
                        host,
                        AiAction::RotateToDirection {
                            angle,
                            force: false,
                        },
                    )?;
                }
                self.emit(host, AiAction::StopNavigator)?;
            }
            0x2007..=0x2009 => {
                self.stop_for_action(host)?;
                self.emit(
                    host,
                    match opcode {
                        0x2007 => AiAction::Switch,
                        0x2008 => AiAction::GetUp,
                        _ => AiAction::BackStep,
                    },
                )?;
                if opcode == 0x2008 {
                    self.secondary &= !FAKE_DEATH;
                }
            }
            0x200a => {
                let side = self.int(command, 0, 0, host, shared)?;
                let yaw = self.self_character(host)?.yaw + if side == 0 { PI } else { 0.0 };
                self.stop_for_action(host)?;
                self.emit(
                    host,
                    AiAction::FakeDown {
                        pitch: -PI / 4.0,
                        yaw,
                        kind: 0xff,
                    },
                )?;
                self.emit(host, AiAction::SetFakeDeath(true))?;
                self.secondary |= FAKE_DEATH;
            }
            0x200b => {
                let target = self.character_operand(command, 0, 0, host, shared)?;
                self.set_target(target, host, shared)?;
            }
            0x200c..=0x200e => {
                let character = self.character_operand(command, 0, 0, host, shared)?;
                if opcode == 0x200d {
                    self.cure_target = character.map(|c| c.handle);
                    self.emit(host, AiAction::SetCureTarget(self.cure_target))?;
                } else if let Some(character) = character {
                    let target = if opcode == 0x200c {
                        character.target
                    } else if character.handle == self.actor {
                        self.cure_target
                    } else {
                        character.cure_target
                    };
                    shared.r[0] = AiRegister::integer(target.unwrap_or(u32::MAX) as i32);
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x200f => self.set_guard(self.int(command, 0, 0, host, shared)? != 0),
            0x2010 => shared.r[0] = AiRegister::integer(i32::from(self.guard_mode())),
            // These two table entries are empty functions in USA retail.
            0x2011..=0x2012 => {}
            0x2013 => {
                let character = self.character_operand(command, 0, 0, host, shared)?;
                let distance = self.float(command, 1, 2, host, shared)?;
                let angle = self.float(command, 2, 4, host, shared)? * RAD_PER_DEG;
                if let Some(character) = character {
                    let [mut x, y, mut z] = character.position;
                    if distance != 0.0 {
                        let (sin, cos) = angle.sin_cos();
                        x += distance * sin;
                        z += distance * cos;
                    }
                    shared.vector = [x, y, z, 1.0];
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x2014 => {
                if let Some(character) = self.character_operand(command, 0, 0, host, shared)? {
                    shared.r[0] = AiRegister::float(radians_degrees_positive(character.yaw));
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x2015 => {
                if let Some(character) = self.character_operand(command, 0, 0, host, shared)? {
                    let class = *ACTION_CLASSES
                        .get(usize::from(character.status))
                        .ok_or_else(|| {
                            AiFault::bare(AiFaultKind::Host(
                                "action status exceeds the retail AI class table".into(),
                            ))
                        })?;
                    shared.r[0] = AiRegister::integer(class);
                    shared.r[1] = AiRegister::integer(i32::from(character.switched));
                    shared.r[2] =
                        AiRegister::integer(i32::from(character.can_first_attack && class != 7));
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x2016 => {
                let id = self.int(command, 0, 0, host, shared)?;
                if let Some(character) = self.character_operand(command, 1, 2, host, shared)? {
                    let results = self.status_param(id, &character, host)?;
                    shared.r[0] = AiRegister::integer(results[0]);
                    shared.r[1] = AiRegister::integer(results[1]);
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x2017 => {
                let id = self.int(command, 0, 0, host, shared)?;
                let mut sums = [0i64; 2];
                let mut count = 0i64;
                for handle in shared.search.handles.clone() {
                    let character = host
                        .character(handle)
                        .ok_or_else(|| AiFault::bare(AiFaultKind::MissingActor(handle)))?;
                    let result = self.status_param(id, &character, host)?;
                    sums[0] += i64::from(result[0]);
                    sums[1] += i64::from(result[1]);
                    count += 1;
                }
                let results = if count > 0 {
                    [(sums[0] / count) as i32, (sums[1] / count) as i32]
                } else {
                    [0; 2]
                };
                shared.r[0] = AiRegister::integer(results[0]);
                shared.r[1] = AiRegister::integer(results[1]);
            }
            0x2018 => {
                if let Some(character) = self.character_operand(command, 0, 0, host, shared)? {
                    let team = character.team;
                    let all = host.characters();
                    let count = all.iter().filter(|c| c.team == team).count();
                    let leader = if team == 0xf {
                        Some(character.handle)
                    } else {
                        all.iter()
                            .find(|c| c.team == team && c.leader)
                            .map(|c| c.handle)
                    };
                    shared.r[0] = AiRegister::integer(i32::from(team));
                    shared.r[1] = AiRegister::integer(i32::from(character.leader));
                    shared.r[2] = AiRegister::integer(count as i32);
                    shared.r[4] = AiRegister::integer(leader.unwrap_or(u32::MAX) as i32);
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x2019..=0x201a => {
                if let Some(character) = self.character_operand(command, 0, 0, host, shared)? {
                    let info = if opcode == 0x2019 {
                        character.last_attack
                    } else {
                        character.last_damage
                    };
                    if let Some(info) = info {
                        self.write_ad_results(
                            info,
                            opcode == 0x201a,
                            &character,
                            host,
                            shared,
                            false,
                        )?;
                    }
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x201b..=0x201e => {
                if let Some(character) = self.character_operand(command, 0, 0, host, shared)? {
                    if character.handle == self.actor {
                        execution.diagnostic(17, shared, opcode);
                    } else {
                        let me = self.self_character(host)?;
                        if opcode == 0x201b {
                            shared.r[0] = AiRegister::float(
                                xz_distance(me.position, character.position)
                                    - me.radius
                                    - character.radius,
                            );
                        } else {
                            let angle = direction_to(me.position, character.position);
                            if opcode == 0x201c {
                                shared.r[0] = AiRegister::float(radians_degrees_positive(angle));
                            } else {
                                let difference = angle_difference(
                                    angle,
                                    me.yaw + if opcode == 0x201e { PI } else { 0.0 },
                                );
                                shared.r[0] = AiRegister::float(180.0 * difference.abs() / PI);
                                shared.r[1] = AiRegister::float(180.0 * difference / PI);
                            }
                        }
                    }
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x201f => {
                let mode = self.int(command, 0, 0, host, shared)? as u32;
                let a = self.int(command, 1, 2, host, shared)?;
                let b = self.int(command, 2, 4, host, shared)?;
                self.search(mode, a, b, host, shared)?;
            }
            0x2020 => {
                if let Some(character) = self.character_operand(command, 0, 0, host, shared)? {
                    let tactics = character.tactics;
                    shared.r[0] = AiRegister::integer(tactics.map_or(0, |t| i32::from(t.id)));
                    shared.r[1] = AiRegister::integer(
                        tactics.and_then(|t| t.target).unwrap_or(u32::MAX) as i32,
                    );
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x2021 => {
                let id = self.int(command, 0, 0, host, shared)?;
                let first = self
                    .character_operand(command, 1, 2, host, shared)?
                    .map(|c| c.handle);
                let second = self
                    .character_operand(command, 2, 4, host, shared)?
                    .map(|c| c.handle);
                if !(0..31).contains(&id) {
                    execution.diagnostic(7, shared, opcode);
                } else if !self.self_character(host)?.leader {
                    execution.diagnostic(15, shared, opcode);
                } else {
                    let result = self.emit(
                        host,
                        AiAction::SendTactics {
                            id: id as u8,
                            first,
                            second,
                        },
                    )?;
                    shared.r[0] = AiRegister::integer(i32::from(result >= 0));
                }
            }
            0x2022 => {
                let id = self.int(command, 0, 0, host, shared)?;
                // USA 0x3DC49C has only a signed upper bound.
                if id >= 31 {
                    execution.diagnostic(7, shared, opcode);
                } else {
                    self.emit(host, AiAction::RemoveTactics { id: id as u32 })?;
                }
            }
            0x2023 => {
                let id = self.int(command, 0, 0, host, shared)?;
                if !(0..11).contains(&id) {
                    execution.diagnostic(7, shared, opcode);
                } else if !self.self_character(host)?.leader {
                    execution.diagnostic(15, shared, opcode);
                } else {
                    shared.pending_formation = id as i16;
                }
            }
            0x2024 => {
                let height = self.int(command, 0, 0, host, shared)? as f32;
                self.emit(
                    host,
                    AiAction::FlyingHeight {
                        height,
                        range: 10.0,
                    },
                )?;
            }
            0x2025 => {
                let speed = self.float(command, 0, 0, host, shared)?;
                self.emit(host, AiAction::FlyingSpeed(speed))?;
            }
            0x2026 => {
                let trigger = self.int(command, 0, 0, host, shared)?;
                let reaction = self.int(command, 1, 2, host, shared)?;
                let p1 = self.float(command, 2, 4, host, shared)?;
                let p2 = self.float(command, 3, 6, host, shared)?;
                if !(0..5).contains(&trigger) || !(0..4).contains(&reaction) {
                    execution.diagnostic(7, shared, opcode);
                } else {
                    self.set_weak_point(trigger as u8, reaction as u8, p1, p2)?;
                }
            }
            0x2027 => {
                let trigger = self.int(command, 0, 0, host, shared)? as u8;
                let point = self
                    .weak_points
                    .iter()
                    .find(|p| p.trigger == trigger && trigger != 0);
                shared.r[0] = AiRegister::integer(i32::from(point.is_some_and(|p| p.active)));
                shared.r[1] =
                    AiRegister::integer(i32::from(point.is_some_and(|p| p.ever_triggered)));
            }
            0x2028 => {
                if self.decoy_countdown == 0 {
                    self.decoy_time = host.globals().battle_frames;
                    self.decoy_countdown = 2;
                }
            }
            0x2029 => {
                let rate = self.int(command, 0, 0, host, shared)?;
                if i32::from(self.auto_chain_rate) < rate {
                    self.auto_chain_rate = rate as u8;
                }
            }
            0x202a => {
                let level = self.int(command, 0, 0, host, shared)?;
                if !(0..4).contains(&level) {
                    execution.diagnostic(7, shared, opcode);
                } else {
                    self.magic_level = level as u8;
                }
            }
            0x202b => {
                let percent = self.int(command, 0, 0, host, shared)?;
                if let Some(character) = self.character_operand(command, 1, 2, host, shared)? {
                    let amount = percent.wrapping_mul(character.hp_max) / 100;
                    self.emit(
                        host,
                        AiAction::CureHp {
                            character: character.handle,
                            amount,
                            display: false,
                        },
                    )?;
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x202c => {
                let distance = self.float(command, 0, 0, host, shared)?;
                self.emit(host, AiAction::SuitableDistance(distance))?;
            }
            0x202d => {
                if let Some(character) = self.character_operand(command, 0, 0, host, shared)? {
                    self.emit(
                        host,
                        AiAction::SetAilment {
                            character: character.handle,
                            ailment: 0,
                            duration: -1.0,
                        },
                    )?;
                } else {
                    Self::missing(execution, shared, opcode);
                }
            }
            0x3000 => {
                let number = self.int(command, 0, 0, host, shared)?;
                match self.query(
                    host,
                    AiHostQuery::StandPosition {
                        number: number as u16,
                    },
                )? {
                    AiHostAnswer::Stand(Some(stand)) => {
                        shared.vector =
                            [stand.position[0], stand.position[1], stand.position[2], 1.0];
                        shared.r[0] = AiRegister::float(180.0 * stand.yaw / PI);
                    }
                    AiHostAnswer::Stand(None) => execution.diagnostic(8, shared, opcode),
                    _ => return Err(AiFault::bare(AiFaultKind::WrongHostAnswer)),
                }
            }
            0x3001 => {
                let yaw = self.self_character(host)?.yaw;
                let value = self.boolean_query(
                    host,
                    AiHostQuery::CanArrange {
                        position: [shared.vector[0], shared.vector[1], shared.vector[2]],
                        yaw,
                    },
                )?;
                shared.r[0] = AiRegister::integer(i32::from(value));
            }
            0x3002 => shared.r[0] = AiRegister::integer(i32::from(host.globals().map)),
            0x3003 => match self.query(host, AiHostQuery::NearestLandscape)? {
                AiHostAnswer::NearestPoint(Some(point)) => {
                    let me = self.self_character(host)?;
                    shared.r[0] = AiRegister::float(xz_distance(me.position, point) - me.radius);
                    shared.r[1] = AiRegister::float(180.0 * direction_to(me.position, point) / PI);
                }
                AiHostAnswer::NearestPoint(None) => {
                    shared.r[0] = AiRegister::float(UNKNOWN_AGE);
                    shared.r[1] = AiRegister::float(0.0);
                }
                _ => return Err(AiFault::bare(AiFaultKind::WrongHostAnswer)),
            },
            0xe000 => {}
            0xe001..=0xe002 => {
                let first = self.character_operand(command, 0, 0, host, shared)?;
                let second = self.character_operand(command, 1, 2, host, shared)?;
                let equal = first.zip(second).is_some_and(|(a, b)| {
                    if opcode == 0xe001 {
                        a.handle == b.handle
                    } else {
                        a.team == b.team && a.team != 0xf
                    }
                });
                shared.r[0] = AiRegister::integer(i32::from(equal));
            }
            _ => return Err(AiFault::bare(AiFaultKind::UnknownOpcode(opcode))),
        }
        Ok(CommandFlow::Continue)
    }

    fn change_global<H: ComThinkHost>(
        &mut self,
        global: u16,
        state: u16,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        if self
            .source
            .globals()
            .get(usize::from(global))
            .and_then(|g| g.states().get(usize::from(state)))
            .is_none()
        {
            return Err(AiFault::bare(AiFaultKind::InvalidFlow {
                global,
                state,
                step: 0,
            }));
        }
        self.close_process(host, shared, execution)?;
        if self.global != global {
            self.m.fill(AiRegister::ZERO);
            self.flags |= ENTER_GLOBAL;
        }
        self.flags |= ENTER_STATE | FLOW_CHANGED;
        self.global = global;
        self.state = state;
        self.step = 0;
        Ok(())
    }

    fn count_results(&self, value: f32, shared: &mut ComThinkShared) -> AiResult<()> {
        let time = registers::truncate_u32_bits(value)?;
        for (index, value) in [time, time / 216_000, time / 3600, time / 60]
            .into_iter()
            .enumerate()
        {
            shared.r[index] = AiRegister::integer(value as i32);
        }
        Ok(())
    }

    fn arithmetic<H: ComThinkHost>(
        &mut self,
        command: &BcbInstruction<'_>,
        host: &H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        let reference = AiRegisterRef::decode(word(command, 0)?);
        let a = self.register(shared, host, reference)?;
        let b = self.number(
            shared,
            host,
            word(command, 1)?,
            command.flags,
            Some(0),
            true,
        )?;
        if reference.bit != 0xff || a.kind == 2 {
            execution.diagnostic(14, shared, command.opcode);
            return Ok(());
        }
        // USA RegDiv tests the source union word, before converting its type.
        if command.opcode == 0x1004 && b.bits == 0 {
            execution.diagnostic(5, shared, command.opcode);
            return Ok(());
        }
        let value = if a.kind == 1 || b.kind == 1 {
            let a = a.as_float();
            let b = b.as_float();
            AiRegister::float(match command.opcode {
                0x1001 => a + b,
                0x1002 => a - b,
                0x1003 => a * b,
                _ => a / b,
            })
        } else {
            let a = a.bits as i32;
            let b = b.bits as i32;
            AiRegister::integer(match command.opcode {
                0x1001 => a.wrapping_add(b),
                0x1002 => a.wrapping_sub(b),
                0x1003 => a.wrapping_mul(b),
                _ => {
                    if a == i32::MIN && b == -1 {
                        i32::MIN
                    } else {
                        a / b
                    }
                }
            })
        };
        self.put_register(shared, host, reference, value)
    }

    fn bitwise<H: ComThinkHost>(
        &mut self,
        command: &BcbInstruction<'_>,
        host: &H,
        shared: &mut ComThinkShared,
    ) -> AiResult<()> {
        let reference = AiRegisterRef::decode(word(command, 0)?);
        let a = self.register(shared, host, reference)?;
        let b = self.number(
            shared,
            host,
            word(command, 1)?,
            command.flags,
            Some(0),
            true,
        )?;
        let value = if reference.bit == 0xff {
            let a = a.as_integer()?;
            let b = b.as_integer()?;
            AiRegister::integer(if command.opcode == 0x1005 {
                a & b
            } else {
                a | b
            })
        } else {
            let bit = u32::from(reference.bit);
            let nonzero = u32::from(b.bits != 0);
            let tested = if command.opcode == 0x1005 {
                bit & nonzero
            } else {
                bit | nonzero
            };
            let newbit = a.bits & 1u32.wrapping_shl(tested) != 0;
            let mask = 1u32.wrapping_shl(bit);
            AiRegister {
                bits: (a.bits & !mask) | if newbit { mask } else { 0 },
                kind: 2,
            }
        };
        self.put_register(shared, host, reference, value)
    }

    fn stop_for_action<H: ComThinkHost>(&self, host: &mut H) -> AiResult<()> {
        for action in [
            AiAction::StopNavigator,
            AiAction::StopMove,
            AiAction::StopRotate,
        ] {
            self.emit(host, action)?;
        }
        Ok(())
    }

    fn move_command<H: ComThinkHost>(
        &self,
        command: &BcbInstruction<'_>,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        let mode = self.int(command, 0, 0, host, shared)?;
        let distance = self.float(command, 1, 2, host, shared)?;
        let degrees = if command.opcode != 0x2003 {
            self.float(command, 2, 4, host, shared)?
        } else {
            0.0
        };
        let flags_at = match command.opcode {
            0x2001..=0x2002 => 4,
            0x2003 => 2,
            _ => 3,
        };
        let mut flags = self.int(command, flags_at, (2 * flags_at) as u8, host, shared)? as u32;
        if !(0..5).contains(&mode) || distance < 0.0 {
            execution.diagnostic(7, shared, command.opcode);
            return Ok(());
        }
        let mode = if mode == 0 { -1 } else { mode as i8 };
        if self.self_character(host)?.formation_member {
            flags |= 8;
        }
        let action = match command.opcode {
            0x2001 => {
                let Some(target) = self.character_operand(command, 3, 6, host, shared)? else {
                    Self::missing(execution, shared, command.opcode);
                    return Ok(());
                };
                AiAction::MoveToCharacter {
                    target: target.handle,
                    mode,
                    distance,
                    angle: degrees * RAD_PER_DEG,
                    flags,
                }
            }
            0x2002 => {
                let stand = self.int(command, 3, 6, host, shared)?;
                let point = if stand > 0 {
                    match self.query(
                        host,
                        AiHostQuery::StandPosition {
                            number: stand as u16,
                        },
                    )? {
                        AiHostAnswer::Stand(Some(stand)) => stand.position,
                        AiHostAnswer::Stand(None) => {
                            execution.diagnostic(8, shared, command.opcode);
                            return Ok(());
                        }
                        _ => return Err(AiFault::bare(AiFaultKind::WrongHostAnswer)),
                    }
                } else {
                    [shared.vector[0], shared.vector[1], shared.vector[2]]
                };
                AiAction::MoveToPoint {
                    point,
                    mode,
                    distance,
                    angle: degrees * RAD_PER_DEG,
                    flags,
                }
            }
            0x2003 => AiAction::MoveToFormation {
                mode,
                distance,
                flags,
            },
            _ => AiAction::MoveDirection {
                mode,
                distance,
                angle: degrees * RAD_PER_DEG,
                flags,
            },
        };
        if command.opcode != 0x2003 {
            self.emit(host, AiAction::StopNavigator)?;
        }
        self.emit(host, AiAction::StopRotate)?;
        self.emit(host, action)?;
        Ok(())
    }

    fn attack_command<H: ComThinkHost>(
        &mut self,
        command: &BcbInstruction<'_>,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
    ) -> AiResult<()> {
        let script_id = self.int(command, 0, 0, host, shared)?;
        let value = self.float(command, 1, 2, host, shared)?;
        if script_id < 0 || value < 0.0 {
            execution.diagnostic(7, shared, command.opcode);
            return Ok(());
        }
        self.stop_for_action(host)?;
        let id = self.concrete_attack(script_id, true, host, shared, execution, command.opcode)?;
        let target = self.self_character(host)?.target;
        let result = match id {
            -2 => self.emit(
                host,
                AiAction::MagicCharge {
                    level: self.magic_level,
                    target,
                },
            )?,
            -3 => self.emit(
                host,
                AiAction::Pray {
                    level: shared.pray_level,
                },
            )?,
            -4 => self.emit(host, AiAction::VoltyBreak)?,
            -5 => self.emit(host, AiAction::Provoke)?,
            i32::MAX => -1,
            _ => self.emit(host, AiAction::Attack { id, target })?,
        };
        // USA 0x3DF0C8/CC stores true only for the virtual action's zero code.
        shared.r[0] = AiRegister::integer(i32::from(result == 0));
        self.auto_chain_rate = 0;
        Ok(())
    }

    fn concrete_attack<H: ComThinkHost>(
        &mut self,
        mut id: i32,
        resolve: bool,
        host: &mut H,
        shared: &mut ComThinkShared,
        execution: &mut Execution,
        opcode: u16,
    ) -> AiResult<i32> {
        shared.pray_level = 0;
        let me = self.self_character(host)?;
        let Some(select) = me.attack_select else {
            return Ok(i32::MAX);
        };
        let allowed = |choice: &&AiAttackChoice| !(me.forbid_miracle && choice.id == -3);
        if id == 200 || id == 201 {
            self.cure_ailment = if id == 200 {
                let Some(target) = self.cure_target.and_then(|handle| host.character(handle))
                else {
                    execution.diagnostic(0, shared, opcode);
                    return Ok(i32::MAX);
                };
                if target.ailment == 0 {
                    return Ok(i32::MAX);
                }
                target.ailment
            } else {
                0
            };
            let mask = 1u16.wrapping_shl(u32::from(self.cure_ailment));
            let Some(choice) = select
                .entries
                .iter()
                .filter(allowed)
                .find(|choice| choice.cure_mask & mask != 0)
            else {
                execution.diagnostic(0, shared, opcode);
                return Ok(i32::MAX);
            };
            id = if choice.category == 2 { 102 } else { 105 };
        }
        if !resolve || !(100..=108).contains(&id) {
            return Ok(id);
        }
        if matches!(id, 100 | 101 | 108) && me.can_chain_attack {
            return Ok(-1);
        }
        match id {
            106 => Ok(-4),
            107 => Ok(-5),
            102 | 105 => {
                if self.cure_target.is_none() {
                    execution.diagnostic(0, shared, opcode);
                    return Ok(i32::MAX);
                }
                let category = (id - 100) as u8;
                let mask = 1u16.wrapping_shl(u32::from(self.cure_ailment));
                if let Some(choice) = select
                    .entries
                    .iter()
                    .filter(allowed)
                    .find(|choice| choice.category == category && choice.cure_mask & mask != 0)
                {
                    shared.pray_level = choice.level;
                    Ok(i32::from(choice.id))
                } else if select.entries.is_empty() {
                    Ok(i32::MAX)
                } else {
                    Ok(id)
                }
            }
            _ => {
                let count = if id == 108 {
                    u32::from(select.counts[0]) + u32::from(select.counts[1])
                } else if id == 104 && me.forbid_miracle {
                    0
                } else {
                    u32::from(select.counts[(id - 100) as usize])
                };
                if count == 0 {
                    return Ok(i32::MAX);
                }
                let mut selected = host.random().draw_modulo(count);
                for choice in &select.entries {
                    if (id == 108 && choice.category <= 1)
                        || (id != 108 && choice.category == (id - 100) as u8)
                    {
                        if selected == 0 {
                            shared.pray_level = choice.level;
                            return Ok(i32::from(choice.id));
                        }
                        selected -= 1;
                    }
                }
                // Native retains the script id when source counts disagree.
                Ok(id)
            }
        }
    }

    pub(super) fn write_ad_results<H: ComThinkHost>(
        &self,
        info: AiLastAdInfo,
        damage: bool,
        character: &AiCharacter,
        host: &H,
        shared: &mut ComThinkShared,
        temporary: bool,
    ) -> AiResult<()> {
        let myself = character.handle == self.actor;
        let mut other = info.other;
        if damage
            && other.is_some_and(|handle| {
                !host
                    .character(handle)
                    .is_some_and(|c| c.can_think_target(true))
            })
        {
            other = None;
        }
        let mut kind = info.kind;
        let mut age = if myself {
            if damage {
                self.damage_age
            } else {
                self.attack_age
            }
        } else {
            host.globals().battle_frames - info.time
        };
        if damage && myself && self.formation_hit_kind != 0 {
            kind = self.formation_hit_kind;
            other = self.formation_attacker;
            age = 0.0;
        }
        let values = [
            info.value,
            other.unwrap_or(u32::MAX) as i32,
            i32::from(kind),
            registers::truncate_u32_bits(age)? as i32,
            info.extra,
        ];
        for (index, value) in values.into_iter().enumerate() {
            if temporary {
                shared.t[index].set_register(AiRegister::integer(value));
            } else {
                shared.r[index] = AiRegister::integer(value);
            }
        }
        Ok(())
    }

    fn status_param<H: ComThinkHost>(
        &self,
        id: i32,
        character: &AiCharacter,
        host: &mut H,
    ) -> AiResult<[i32; 2]> {
        let Some(select) = &character.attack_select else {
            return Ok([0; 2]);
        };
        let Some(param) = AiStatusParam::from_id(id) else {
            return Ok([0; 2]);
        };
        let forbid = usize::from(character.forbid_miracle);
        let direct = match param {
            AiStatusParam::HpPercent => Some([
                truncate_i32(100.0 * character.hp_fraction())?.max(i32::from(character.live)),
                0,
            ]),
            AiStatusParam::CharacterNumber => Some([
                i32::from(character.number()),
                i32::from(character.instance()),
            ]),
            AiStatusParam::AilmentMask => Some([character.ailment_mask() as i32, 0]),
            AiStatusParam::LastAttackKind => Some([
                if character.status == 13 && self.secondary & COMBO_TAKEN == 0 {
                    character.last_attack.map_or(0, |info| i32::from(info.kind))
                } else {
                    0
                },
                0,
            ]),
            AiStatusParam::AttackComposition => Some([i32::from(select.composition), 0]),
            AiStatusParam::HasCategoryThree => Some([i32::from(select.counts[3] > 0), 0]),
            AiStatusParam::CanVolty => Some([
                i32::from(select.can_volty == 1 && !character.forbid_miracle),
                0,
            ]),
            AiStatusParam::CanHealSelf => Some([i32::from(select.heal_hp[forbid]), 0]),
            AiStatusParam::CureSelfMask => Some([i32::from(select.cure_self[forbid]), 0]),
            AiStatusParam::CanHealOthers => Some([i32::from(select.heal_others[forbid]), 0]),
            AiStatusParam::CureOthersMask => Some([i32::from(select.cure_others[forbid]), 0]),
            AiStatusParam::DownCount => Some([truncate_i32(character.down_count)?, 0]),
            AiStatusParam::SenderTimer => Some([
                if self.sender_timer < 0.0 {
                    i32::MAX
                } else {
                    truncate_i32(self.sender_timer)?
                },
                0,
            ]),
            AiStatusParam::TacticsStarting => Some([i32::from(character.tactics_starting), 0]),
            AiStatusParam::ActiveFormation => Some([i32::from(character.active_formation), 0]),
            _ => None,
        };
        if let Some(result) = direct {
            return Ok(result);
        }
        let mut damage = 0u32;
        let mut guard = 0u32;
        let formation = character.active_formation != 0;
        if formation {
            damage = character.damage_chain;
            guard = character.guard_chain;
            for member in host.characters().into_iter().filter(|c| {
                c.handle != character.handle && c.team == character.team && c.formation_member
            }) {
                damage = damage.wrapping_add(member.damage_chain);
                guard = guard.wrapping_add(member.guard_chain);
            }
        }
        let context = AiStatusContext {
            sender_timer: self.sender_timer,
            combo_branch_taken: self.secondary & COMBO_TAKEN != 0,
            formation_damage_chains: formation.then_some(damage),
            formation_guard_chains: formation.then_some(guard),
            navigator_active: self.self_character(host)?.navigator_active,
        };
        match self.query(
            host,
            AiHostQuery::StatusParam {
                character: character.handle,
                param,
                context,
            },
        )? {
            AiHostAnswer::Status(result) => Ok(result),
            _ => Err(AiFault::bare(AiFaultKind::WrongHostAnswer)),
        }
    }
}

fn compare<T: PartialOrd>(a: T, b: T, operator: u8) -> AiResult<bool> {
    Ok(match operator {
        0 => a == b,
        1 => a != b,
        2 => a <= b,
        3 => a < b,
        4 => a >= b,
        5 => a > b,
        _ => return Err(AiFault::bare(AiFaultKind::SystemError(7))),
    })
}

/// Command_GetNearLandscapeDistance 3DF880..3DF894: `sub.s`, `mul.s`,
/// `add.s` x*x + z*z, `sqrt.s`.
pub(super) fn xz_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    use crate::fall_control::ee;
    let x = ee::sub(b[0], a[0]);
    let z = ee::sub(b[2], a[2]);
    ee::sqrt(ee::add(ee::mul(x, x), ee::mul(z, z)))
}
/// atan2f 121678 of the `sub.s` deltas b - a (GetDirectionTo 3DBEA0,
/// GetNearLandscapeDistance 3DF8B4); GetDirectionTo's fmodf fold is left to
/// the callers' angle_difference.
pub(super) fn direction_to(a: [f32; 3], b: [f32; 3]) -> f32 {
    use crate::fall_control::ee;
    crate::world::fall_ground::atan2f(ee::sub(b[0], a[0]), ee::sub(b[2], a[2]))
}
pub(super) fn angle_difference(angle: f32, from: f32) -> f32 {
    let two_pi = f32::from_bits(0x40c9_0fdb);
    let mut angle = angle % two_pi;
    let mut from = from % two_pi;
    if angle < 0.0 {
        angle += two_pi;
    }
    if from < 0.0 {
        from += two_pi;
    }
    let mut difference = angle - from;
    if difference > PI {
        difference -= two_pi;
    } else if difference < -PI {
        difference += two_pi;
    }
    difference
}
fn radians_degrees_positive(angle: f32) -> f32 {
    let mut degrees = 180.0 * angle / PI;
    degrees %= 360.0;
    if degrees < 0.0 {
        degrees += 360.0;
    }
    degrees
}
