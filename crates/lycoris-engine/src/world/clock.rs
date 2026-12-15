use crate::commands::DecodedCommand;
use lycoris_core::Severity;
use std::io;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TimeTransitionEnvironment {
    pub actors: std::collections::BTreeMap<crate::actors::ActorId, u8>,
    pub camera_halted: bool,
    pub scripts_halted: bool,
    pub saved_clock: Option<ClockEnvironment>,
    pub saved_map_halt: Option<u8>,
}
impl TimeTransitionEnvironment {
    pub fn retained_bytes(&self) -> usize {
        self.actors.len() * (std::mem::size_of::<crate::actors::ActorId>() + 32)
    }
}

pub const SECOND_TICKS: i32 = 60;

pub const MINUTE_TICKS: i32 = 3_600;

pub const HOUR_TICKS: i32 = 0x0003_4BC0;

pub const DAY_TICKS: i32 = 0x004F_1A00;

pub const WRAP_TICKS: u32 = 0x70C8_1200;

pub const DAYS_PER_WRAP: i32 = 365;

pub const DAY_FRAME_DIVISOR: f32 = 43_563.0;

pub const TICKS_PER_SYNC: f32 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorldClock {
    /// The two world-clock counters, in ticks.
    pub counters: [i32; 2],
    /// Config bit 29: which counter selector 0 and every "current clock" reader
    /// names.
    pub selected: u8,
    /// Whether each counter runs (config bits 30 and 31).
    pub running: [bool; 2],

    pub enabled: bool,

    pub saved: Option<ClockEnvironment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClockEnvironment {
    pub counters: [i32; 2],
    pub selected: u8,
    pub running: [bool; 2],
    pub enabled: bool,
}

impl Default for WorldClock {
    fn default() -> Self {
        Self {
            counters: [0; 2],
            selected: 0,
            running: [false; 2],
            // Bit 28 is set in every one of the eleven savestates, so the gate
            // itself is not what stops a clock; the per-counter bit is.
            enabled: true,
            saved: None,
        }
    }
}

impl WorldClock {
    /// The counter every "current clock" reader takes: the selected one.
    #[must_use]
    pub fn current(&self) -> i32 {
        self.counter(usize::from(self.selected & 1))
    }

    #[must_use]
    pub fn counter(&self, index: usize) -> i32 {
        self.counters.get(index).copied().unwrap_or(0)
    }

    /// Config bit 28 and the counter's own bit 30/31, the last two of the
    /// world-time gates (`World::radiata_time_enable`).
    #[must_use]
    pub fn runnable(&self, index: usize) -> bool {
        self.enabled && self.running.get(index).copied().unwrap_or(false)
    }

    #[must_use]
    pub fn sync_delta(sync: f32) -> i32 {
        (TICKS_PER_SYNC * sync) as i32
    }

    /// Advance by the clock's own two gates only (`runnable`).
    pub fn advance(&mut self, sync: f32) {
        self.advance_counters(sync, [self.runnable(0), self.runnable(1)]);
    }

    /// The scene's run advances each counter whose world-time gate answered
    /// true.
    pub fn advance_counters(&mut self, sync: f32, enabled: [bool; 2]) {
        let delta = Self::sync_delta(sync);
        for (counter, enabled) in self.counters.iter_mut().zip(enabled) {
            if enabled {
                let advanced = (*counter as u32).wrapping_add(delta as u32) % WRAP_TICKS;
                *counter = advanced as i32;
            }
        }
    }

    /// A negative index takes the selected counter, any other is masked to
    /// `index & 1`, so command 0x13's selector 3 (index 2) writes counter 0.
    pub fn set_running(&mut self, index: i32, enable: bool) {
        let index = if index < 0 {
            usize::from(self.selected & 1)
        } else {
            (index & 1) as usize
        };
        self.running[index] = enable;
    }

    fn resolve_index(&self, index: i32) -> i32 {
        if index < 0 {
            i32::from(self.selected & 1)
        } else {
            index
        }
    }

    pub fn set_time(&mut self, index: i32, fields: TimeFields) {
        let index = self.resolve_index(index);
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        if index >= self.counters.len() {
            return;
        }
        let clock = self.counter(index);
        let parts = TimeParts::split(clock);

        let pick = |given: i32, own: i32, modulus: i32| {
            if given < 0 { own } else { given % modulus }
        };
        let day = pick(fields.day, parts.day, DAYS_PER_WRAP);
        let hour = pick(fields.hour, parts.hour, 24);
        let minute = pick(fields.minute, parts.minute, 60);
        let second = pick(fields.second, parts.second, 60);
        let frame = pick(fields.frame, parts.frame, 60);
        if let Some(slot) = self.counters.get_mut(index) {
            *slot = day
                .wrapping_mul(DAY_TICKS)
                .wrapping_add(hour.wrapping_mul(HOUR_TICKS))
                .wrapping_add(minute.wrapping_mul(MINUTE_TICKS))
                .wrapping_add(second.wrapping_mul(SECOND_TICKS))
                .wrapping_add(frame);
        }
    }

    pub fn set_counter(&mut self, index: i32, ticks: i32) {
        let index = self.resolve_index(index);
        if let Ok(index) = usize::try_from(index)
            && let Some(slot) = self.counters.get_mut(index)
        {
            *slot = ticks;
        }
    }

    #[must_use]
    pub fn day_frame_of(ticks: i32) -> f32 {
        let day = DAY_TICKS as u32;
        ((ticks as u32) % day) as f32 / DAY_FRAME_DIVISOR
    }

    #[must_use]
    pub fn day_frame(&self) -> f32 {
        Self::day_frame_of(self.current())
    }

    pub fn push_environment(&mut self, select: u32) {
        if self.saved.is_some() {
            return;
        }
        self.saved = Some(ClockEnvironment {
            counters: self.counters,
            selected: self.selected,
            running: self.running,
            enabled: self.enabled,
        });
        if select != 0 {
            // This writes config byte 3 bit 4 (enable), not bit 5 (counter
            // selector). The selected clock is only saved here.
            self.enabled = (select - 1) & 1 != 0;
        }
    }

    pub fn pop_environment(&mut self) {
        let Some(saved) = self.saved.take() else {
            return;
        };
        self.enabled = saved.enabled;
        self.selected = saved.selected;
        self.running = saved.running;
        self.counters = saved.counters;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimeParts {
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    /// The sub-second remainder, `0..60`.
    pub frame: i32,
}

impl TimeParts {
    #[must_use]
    pub fn split(clock: i32) -> Self {
        let day = clock / DAY_TICKS;
        let rest = clock % DAY_TICKS;
        let hour = rest / HOUR_TICKS;
        let rest = rest % HOUR_TICKS;
        let minute = rest / MINUTE_TICKS;
        let rest = rest % MINUTE_TICKS;
        let second = rest / SECOND_TICKS;
        let frame = rest % SECOND_TICKS;
        Self {
            day,
            hour,
            minute,
            second,
            frame,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimeFields {
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    pub frame: i32,
}

impl TimeFields {
    pub const KEEP: Self = Self {
        day: -1,
        hour: -1,
        minute: -1,
        second: -1,
        frame: -1,
    };
}

impl Default for TimeFields {
    fn default() -> Self {
        Self::KEEP
    }
}

#[must_use]
pub fn condition_left(clock: i32, byte0: u8) -> i32 {
    let parts = TimeParts::split(clock);
    let mut left = 0i32;
    if byte0 & 0x1 != 0 {
        left = left.wrapping_add(parts.second.wrapping_mul(SECOND_TICKS));
    }
    if byte0 & 0x2 != 0 {
        left = left.wrapping_add(parts.minute.wrapping_mul(MINUTE_TICKS));
    }
    if byte0 & 0x4 != 0 {
        left = left.wrapping_add(parts.hour.wrapping_mul(HOUR_TICKS));
    }
    if byte0 & 0x8 != 0 {
        left = left.wrapping_add(parts.day.wrapping_mul(DAY_TICKS));
    }
    left
}

#[must_use]
pub fn condition_clock_index(byte0: u8) -> Option<i32> {
    match (byte0 >> 4) & 3 {
        // The sign test fails for `sel - 1 == -1`, so selector 0 reads bit 29.
        0 => Some(-1),
        1 => Some(0),
        2 => Some(1),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// The three script commands, decoded
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClockWrite {
    SetTime(TimeFields),

    ToEventValue {
        value_id: u32,
    },

    FromEventValue {
        value_id: u32,
    },
    /// Mode 3: the ladder falls through with nothing to do.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Command12 {
    pub index: i32,
    pub write: ClockWrite,

    pub run_schedules: bool,

    pub day_refused_by_schedule_bit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Command13 {
    /// `arg & 3`: `0` keeps the current clock (bit 29), otherwise `(arg&3)-1`.
    pub index: i32,

    pub set_selected: bool,

    pub enable: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Command11 {
    pub mask: u32,
    pub control: u32,
    pub pop: bool,

    pub time: bool,

    pub select: u32,

    pub map_animation: bool,

    pub map_animation_select: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Command12c5 {
    pub day: Option<DayArgument>,

    pub target_hour: Option<i32>,

    pub target_minute: Option<i32>,
    /// `arg & 3` itself, before the ladder — kept because the ladder is not a
    /// pass-through and a report that names the mode should be able to name
    /// the operand that produced it.
    pub mode_argument: u8,

    pub transition_mode: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DayArgument {
    /// The operand halfword itself.
    Absolute(i32),

    Current,
}

pub const STEP4_ARMS: [u32; 13] = [
    0x003B_7DC8,
    0x003B_73D8,
    0x003B_7580,
    0x003B_75F8,
    0x003B_7630,
    0x003B_78E0,
    0x003B_79C8,
    0x003B_79E8,
    0x003B_7AD0,
    0x003B_7B28,
    0x003B_7BA0,
    0x003B_7C48,
    0x003B_7CB0,
];

pub const STEP4_FADE_FRAMES: f32 = 15.0;

pub const STEP4_FADE_OUT_END: u32 = 0x8000_0000;
pub const STEP4_FADE_OUT_FLAGS: u32 = 17;

pub const STEP4_FADE_IN_START: u32 = 0x8000_0000;
pub const STEP4_FADE_IN_FLAGS: u32 = 16;

pub const STEP4_CHANGE_MAP_SLOT: usize = 1;
pub const STEP4_CHANGE_MAP_FLAGS: u16 = 179;

pub const STEP4_BACKGROUND_BIT: u8 = 0x40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimeTransition {
    pub mode: u8,
    /// The target hour, `0..24`.
    pub target_hour: u8,
    /// The target minute, `0..60`.
    pub target_minute: u8,

    pub step: u8,

    pub sub_state: u8,

    pub started_tick: u64,
    /// The tick state 5 wrote the clock, once it has.
    pub applied_tick: Option<u64>,

    pub load_hold: u32,
}

impl TimeTransition {
    #[must_use]
    pub fn armed(command: &Command12c5, hour: i32, minute: i32, tick: u64, load_hold: u32) -> Self {
        Self {
            mode: command.transition_mode,

            target_hour: (hour.rem_euclid(24)) as u8,
            target_minute: (minute.rem_euclid(60)) as u8,
            step: 2,
            sub_state: 0,
            started_tick: tick,
            applied_tick: None,
            load_hold,
        }
    }

    #[must_use]
    pub fn arm(&self) -> u32 {
        STEP4_ARMS
            .get(usize::from(self.sub_state))
            .copied()
            .unwrap_or(STEP4_ARMS[0])
    }

    #[must_use]
    pub fn target_counter(&self, clock: i32) -> i32 {
        let mut counter = WorldClock {
            counters: [clock, 0],
            ..WorldClock::default()
        };
        counter.set_time(
            0,
            TimeFields {
                day: -1,
                hour: i32::from(self.target_hour),
                minute: i32::from(self.target_minute),
                second: 0,
                frame: 0,
            },
        );
        add_one_day(counter.counter(0))
    }
}

#[must_use]
pub fn add_one_day(clock: i32) -> i32 {
    ((clock as u32).wrapping_add(DAY_TICKS as u32) % WRAP_TICKS) as i32
}

/// The four world-clock commands, as one request payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClockCommand {
    /// `0x11`.
    Environment(Command11),
    /// `0x12`.
    Write(Command12),
    /// `0x13`.
    Enable(Command13),
    /// `0xC5`.
    Transition(Command12c5),
}

fn expect(command: &DecodedCommand, opcode: u8) -> io::Result<()> {
    if command.opcode != opcode {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "opcode {:#04x} was decoded as {opcode:#04x}",
                command.opcode
            ),
        ));
    }
    Ok(())
}

pub fn command_11(command: &DecodedCommand) -> io::Result<Command11> {
    expect(command, 0x11)?;
    let word0 = command.word(0)?;
    let word1 = command.operands.get(1).copied().unwrap_or(0);
    Ok(Command11 {
        mask: word0,
        control: word1,
        pop: command.argument & 1 != 0,
        time: word0 & 1 != 0,
        select: word1 & 3,
        map_animation: word0 & 2 != 0,
        map_animation_select: (word1 >> 4) & 3,
    })
}

pub fn command_12(command: &DecodedCommand) -> io::Result<Command12> {
    expect(command, 0x12)?;
    let argument = command.argument;
    let word0 = command.word(0)?;
    let index = i32::from(argument & 3) - 1;
    let run_schedules = (argument >> 4) & 1 != 0;
    let mode = (argument >> 2) & 3;

    let keep = |value: u32, sentinel: u32| {
        if value == sentinel { -1 } else { value as i32 }
    };
    let write = match mode {
        0 => ClockWrite::SetTime(TimeFields {
            day: if run_schedules {
                -1
            } else {
                keep(word0 >> 23, 0x1ff)
            },
            hour: keep((word0 >> 18) & 0x1f, 0x1f),
            minute: keep((word0 >> 12) & 0x3f, 0x3f),
            second: keep((word0 >> 6) & 0x3f, 0x3f),
            frame: keep(word0 & 0x3f, 0x3f),
        }),
        1 => ClockWrite::ToEventValue { value_id: word0 },
        2 => ClockWrite::FromEventValue { value_id: word0 },
        _ => ClockWrite::None,
    };
    Ok(Command12 {
        index,
        write,
        run_schedules,
        day_refused_by_schedule_bit: mode == 0 && run_schedules && (word0 >> 23) != 0x1ff,
    })
}

pub fn command_13(command: &DecodedCommand) -> io::Result<Command13> {
    expect(command, 0x13)?;
    let argument = command.argument;
    let selector = argument & 3;
    Ok(Command13 {
        index: if selector == 0 {
            -1
        } else {
            i32::from(selector) - 1
        },
        set_selected: argument & 0x20 != 0,
        enable: match (argument >> 6) & 3 {
            0 => None,
            1 => Some(false),
            _ => Some(true),
        },
    })
}

pub fn command_c5(command: &DecodedCommand) -> io::Result<Command12c5> {
    expect(command, 0xc5)?;
    let word0 = command.word(0)?;
    let minute = word0 & 0xff;
    let hour = (word0 >> 8) & 0xff;
    let day = word0 >> 16;
    Ok(Command12c5 {
        day: match day {
            0 => None,
            0xffff => Some(DayArgument::Current),
            other => Some(DayArgument::Absolute(other as i32)),
        },
        target_hour: (hour != 0xff).then_some(hour as i32),
        target_minute: (minute != 0xff).then_some(minute as i32),
        mode_argument: command.argument & 3,

        transition_mode: match command.argument & 3 {
            2 => 2,
            1 => 3,
            _ => 1,
        },
    })
}

/// Route one of the four world-clock opcodes to its decoder.
pub fn decode(command: &DecodedCommand) -> io::Result<ClockCommand> {
    match command.opcode {
        0x11 => command_11(command).map(ClockCommand::Environment),
        0x12 => command_12(command).map(ClockCommand::Write),
        0x13 => command_13(command).map(ClockCommand::Enable),
        0xc5 => command_c5(command).map(ClockCommand::Transition),
        opcode => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("opcode {opcode:#04x} is not a world-clock command"),
        )),
    }
}

/// The four opcodes [`decode`] answers for.
#[must_use]
pub fn owns(opcode: u8) -> bool {
    matches!(opcode, 0x11 | 0x12 | 0x13 | 0xc5)
}

// ---------------------------------------------------------------------------
// The session side
// ---------------------------------------------------------------------------

impl super::World {
    pub fn advance_world_clock(&mut self, sync: f32) {
        self.advance_world_clock_gated(sync, &crate::flags::EventFlags::from_words([0; 256]));
    }

    pub fn advance_world_clock_gated(&mut self, sync: f32, flags: &crate::flags::EventFlags) {
        if self.policy.world_clock_start_ticks.is_none() {
            self.note_once(
                "session.clock.start_unstated",
                format!(
                    "No starting world time was supplied, so both counters start at 0 (day frame 0.0000). A starting value can be provided as session input; for reference, 13:00 is {} ticks.",
                    13 * HOUR_TICKS
                ),
                None,
            );
        }
        if flags.get(0) || flags.get(99) {
            self.note_once(
                "session.clock.event_flag_stops_counters",
                "Event flag 0 or 99 is set, so both world-clock counters remain paused. Scripts commonly hold flag 0 for the duration of a cutscene."
                    .to_owned(),
                None,
            );
        }
        if self.application.flags_174 & 0x0c != 0 {
            self.note_once(
                "session.clock.transition_halts_counters",
                "A time change is requested (application flag bits 2..3), so both world-clock counters remain paused until the transition clears it."
                    .to_owned(),
                None,
            );
        }
        let enabled = [
            self.radiata_time_enable(0, flags),
            self.radiata_time_enable(1, flags),
        ];
        self.map.world_clock.advance_counters(sync, enabled);
    }

    /// The world-time gate, asked for each counter by the scene's run before it
    /// advances it.
    #[must_use]
    pub fn radiata_time_enable(&self, index: usize, flags: &crate::flags::EventFlags) -> bool {
        let application = self.application.flags_174;
        let system = self.system_parameters.app_flags_177();
        // Only counters 0 and 1.
        index < 2
            // The application's time-change request (bits 2..3) and its
            // application request (bit 0).
            && application & 0x0d == 0
            // The system's debug pause (bit 7), its pause/storage pair
            // (bits 2..3) and reset bit 1.
            && system & 0x8e == 0
            && self.in_game_pause.last_mask == 0
            // Config event flags 0 and 99.
            && !flags.get(0)
            && !flags.get(99)
            // The field task's reaction bit, set while a mode 12/13
            // reaction runs.
            && !(self.field_active && self.talk_action_running)
            // Config bit 28, then the counter's bit.
            && self.map.world_clock.runnable(index)
    }

    /// Apply one decoded world-clock command.
    pub(super) fn world_clock_command(
        &mut self,
        request: ClockCommand,
        event_value: Option<i32>,
    ) -> io::Result<Option<(i32, u32)>> {
        Ok(match request {
            ClockCommand::Environment(command) => {
                self.script_environment_command(command)?;
                None
            }
            ClockCommand::Enable(command) => {
                self.clock_enable(command);
                None
            }
            ClockCommand::Write(command) => self.clock_write(command, event_value),
            ClockCommand::Transition(command) => {
                self.clock_transition(command);
                None
            }
        })
    }

    fn clock_enable(&mut self, command: Command13) {
        let clock = &mut self.map.world_clock;
        let index = if command.index < 0 {
            i32::from(clock.selected & 1)
        } else {
            command.index
        };
        if command.set_selected {
            clock.selected = (index & 1) as u8;
        }
        if let Some(enable) = command.enable {
            clock.set_running(index, enable);
        }
        self.executed();
    }

    fn clock_write(&mut self, command: Command12, event_value: Option<i32>) -> Option<(i32, u32)> {
        if command.day_refused_by_schedule_bit {
            self.note_once(
                "session.clock.day_with_schedule_bit",
                "Time opcode 0x12 requested a day change while rerunning schedules (error 722; context 10026/3). The day argument is ignored and the remaining requested values are applied."
                    .to_owned(),
                Some(0x12),
            );
        }

        let index = if command.index < 0 {
            i32::from(self.map.world_clock.selected & 1)
        } else {
            command.index
        };
        let before = usize::try_from(index).map_or(0, |index| self.map.world_clock.counter(index));
        let mut event_write = None;
        match command.write {
            ClockWrite::SetTime(fields) => self.map.world_clock.set_time(command.index, fields),
            ClockWrite::ToEventValue { value_id } => {
                event_write = i32::try_from(value_id).ok().map(|id| (id, before as u32));
            }
            ClockWrite::FromEventValue { .. } => {
                if let Some(value) = event_value {
                    self.map.world_clock.set_counter(command.index, value);
                }
            }
            ClockWrite::None => {}
        }
        if command.run_schedules && self.map.world_clock.selected & 1 == 0 {
            let after =
                usize::try_from(index).map_or(0, |index| self.map.world_clock.counter(index));
            if before as u32 / DAY_TICKS as u32 != after as u32 / DAY_TICKS as u32 {
                // Error 10026: the clock-set command 0x12 does not rebuild
                // schedules across days. Command 0xC5 owns that transition.
                self.note(
                    Severity::Error,
                    "session.clock.schedule_day_changed",
                    "Time opcode 0x12 schedule traversal changed the day (error 10026)".into(),
                    Some(0x12),
                );
            } else if (before as u32) < after as u32 {
                for number in 0..crate::person::PERSON_COUNT as u16 {
                    crate::person_progress::traverse(self, number);
                }
            } else {
                for person in &mut self.persons.people {
                    person.last_clock = 0;
                    person.current_time = 0;
                }
            }
        }

        self.executed();
        event_write
    }

    fn clock_transition(&mut self, command: Command12c5) {
        let entry = self.map.world_clock.counter(0);
        let parts = TimeParts::split(entry);

        if let Some(day) = command.day {
            let day = match day {
                DayArgument::Current => parts.day,
                DayArgument::Absolute(day) => day,
            };
            self.map.world_clock.set_time(
                0,
                TimeFields {
                    day: day.wrapping_sub(1),
                    ..TimeFields::KEEP
                },
            );
        }

        let hour = command.target_hour.unwrap_or(parts.hour);
        let minute = command.target_minute.unwrap_or(parts.minute);
        let tick = self.tick;
        let load_hold = self.policy.time_transition_frames;
        let armed = TimeTransition::armed(&command, hour, minute, tick, load_hold);
        if let Some(seed) = &mut self.session_seed {
            seed.state
                .config
                .set_clock_target(armed.target_hour, armed.target_minute);
        }

        match self.map.time_transition.as_mut() {
            Some(existing) => {
                existing.mode = armed.mode;
                existing.target_hour = armed.target_hour;
                existing.target_minute = armed.target_minute;
            }
            None => self.map.time_transition = Some(armed),
        }

        // Command 0xC5 publishes the mode request before installing its
        // type-9/flags-1 script wait.
        self.application.flags_174 =
            (self.application.flags_174 & !0x0c) | ((command.transition_mode & 3) << 2);

        self.pending_map_wait = Some(crate::wait::TriggerRecord {
            loading: Default::default(),
            kind: 9,
            argument: 0,
            flags: 1,
            payload: 0,
        });
        self.note_once_dynamic(
            format!("session.clock.transition_armed:{command:?}"),
            "session.clock.transition_armed",
            format!(
                "Time transition {command:?} targets {:02}:{:02}, using mode {} from argument {}. The calling script receives a type-9 wait with flags 1. Transition state 5 applies the target; world time remains paused until state 12 completes.",
                armed.target_hour, armed.target_minute, armed.mode, command.mode_argument
            ),
            Some(0xc5),
        );
        self.executed();
    }

    pub fn run_time_transition(&mut self) -> io::Result<()> {
        self.run_time_transition_inner(None, None)
    }

    /// Field step 2: observe clock 0 at 23:59, clamp it and arm the authored 00:01
    /// transition. Clock writes themselves do not dispatch this field task.
    pub(crate) fn run_time_transition_scripts(
        &mut self,
        interpreter: &mut crate::interpreter::Interpreter,
        assets: &mut dyn super::EventAssets,
    ) -> io::Result<()> {
        if self.field_active && self.map.time_transition.is_none() && self.map.transition.is_none()
        {
            let clock = self.map.world_clock.counter(0) as u32;
            let within_day = clock % DAY_TICKS as u32;
            const BOUNDARY: u32 = 0x004f_0bf0;
            if within_day >= BOUNDARY {
                self.map
                    .world_clock
                    .set_counter(0, (clock - within_day + BOUNDARY) as i32);
                if !interpreter.flags.get(0) && !interpreter.flags.get(99) {
                    // Field step 2 writes mode 3 into the same request bits
                    // when arming the midnight change.
                    self.application.flags_174 = (self.application.flags_174 & !0x0c) | 0x0c;
                    if let Some(seed) = &mut self.session_seed {
                        seed.state.config.set_clock_target(0, 1);
                    }
                    self.map.time_transition = Some(TimeTransition {
                        mode: 3,
                        target_hour: 0,
                        target_minute: 1,
                        step: 2,
                        sub_state: 0,
                        started_tick: self.tick,
                        applied_tick: None,
                        load_hold: 0,
                    });
                }
            }
        }
        self.run_time_transition_inner(Some(assets), Some(interpreter))
    }

    fn run_time_transition_inner(
        &mut self,
        assets: Option<&mut dyn super::EventAssets>,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        let Some(transition) = self.map.time_transition else {
            return Ok(());
        };
        match transition.step {
            2 => self.time_transition_step2(),
            4 => self.time_transition_step4(transition, assets, interpreter)?,

            _ => {}
        }
        Ok(())
    }

    fn restore_clock_time_environment(&mut self) {
        if let Some(saved) = self.clock_environment.saved_clock.take() {
            let clock = &mut self.map.world_clock;
            clock.counters = saved.counters;
            clock.selected = saved.selected;
            clock.running = saved.running;
            clock.enabled = saved.enabled;
        }
    }

    fn restore_clock_actor_halts(&mut self) {
        for (id, saved) in std::mem::take(&mut self.clock_environment.actors) {
            self.set_character_halt(id, saved, 0xff);
        }
    }

    pub(crate) fn time_transition_persons_halted(&self) -> bool {
        self.map.time_transition.is_some_and(|transition| {
            transition.step == 4 && (5..=9).contains(&transition.sub_state)
        })
    }

    pub(crate) fn time_transition_camera_halted(&self) -> bool {
        self.clock_environment.camera_halted
    }

    fn time_transition_step2(&mut self) {
        self.clock_environment.actors = self
            .actors
            .iter()
            .map(|actor| (actor.id, actor.halt_mask))
            .collect();
        self.set_all_character_halts(8, 8);
        self.clock_environment.camera_halted = true;
        self.clock_environment.scripts_halted = true;

        let clock = &mut self.map.world_clock;
        self.clock_environment.saved_clock = Some(ClockEnvironment {
            counters: clock.counters,
            selected: clock.selected,
            running: clock.running,
            enabled: clock.enabled,
        });
        clock.selected = 0;

        self.clock_environment.saved_map_halt = Some(self.map.animation.halt_byte());
        self.map.animation.set_halt(
            super::map_animation::HALT_SCENE_ENVIRONMENT,
            super::map_animation::HALT_SCENE_ENVIRONMENT,
        );
        if let Some(transition) = self.map.time_transition.as_mut() {
            transition.step = 4;
            transition.sub_state = 1;
        }
    }

    fn time_transition_step4(
        &mut self,
        transition: TimeTransition,
        mut assets: Option<&mut dyn super::EventAssets>,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        match transition.sub_state {
            1 => {
                // Step 4 state 1 enables the fast model run.
                self.model_resources.set_fast(true);
                if let Some(assets) = assets.as_deref_mut() {
                    let mut channel = super::audio::VoiceChannel {
                        tick: self.tick,
                        generation: self.audio_generation,
                        voice_timing: self.policy.voice_timing,
                        dual_voice_wait: self.policy.dual_voice_wait,
                        voice_slot_release: self.policy.voice_slot_release_runs,
                        voice_load: self.policy.voice_load_runs,
                        state: &mut self.audio,
                        assets,
                        requests: &mut self.audio_requests,
                        notes: &mut self.audio_notes,
                        speaker_pans: &[],
                    };
                    self.talk.runtime.rmf_exit(&mut channel);
                    // Step 4 also stops the type-2 sounds (2, 6), whether or not
                    // the talk owns an open window.
                    crate::message::talk::VoiceSink::stop_voice(&mut channel);
                } else {
                    // Detached clock stepping has no asset provider, but must
                    // still release both type-2 voice owners.
                    if self.audio.voice.playing() {
                        self.audio.voices_cut = self.audio.voices_cut.saturating_add(1);
                    }
                    self.audio.cut_voices();
                    self.talk
                        .runtime
                        .rmf_exit(&mut crate::message::talk::NoVoiceSink);
                }
                self.push_audio_request(super::audio::stop_type_se(2, 6));
                let mut talk_events = Vec::new();
                self.talk.runtime.take_events(&mut talk_events);
                for event in &talk_events {
                    self.route_message_event(event);
                }
                self.talk.snapshot = self.talk.runtime.snapshot(self.tick);
                // Each flag loop has a one-iteration back edge.
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    interpreter.flags.set(324, false);
                }
                self.push_audio_request(super::audio::stop_type_se(4, 30));
                if let Some(assets) = assets.as_deref_mut() {
                    self.release_field_preloads(assets);
                    if self.persons.assets.is_none() {
                        self.persons.assets = assets.person_schedule_assets()?;
                    }
                }
                if transition.mode != 1 && self.event_file != Some(800) {
                    if let (Some(scripts), Some(assets)) =
                        (interpreter.as_deref_mut(), assets.as_deref_mut())
                    {
                        scripts.load_script_file(
                            &mut super::WorldHost {
                                world: self,
                                assets,
                            },
                            800,
                        )?;
                    } else {
                        // Detached clock inspection owns no script slot array.
                        self.script_files.seed(self.event_file);
                        self.script_files.request(800);
                        self.script_files.commit(0, Some(800));
                        self.event_file = Some(800);
                        self.event_file_ready_tick = self.tick + 1;
                    }
                }

                if transition.mode == 1 {
                    self.set_transition_sub_state(4);
                    return Ok(());
                }

                if transition.mode == 3 && self.transition_fade_working() & 2 == 0 {
                    let effect = crate::fade::ColorFade::new(
                        0,
                        STEP4_FADE_OUT_END,
                        STEP4_FADE_FRAMES,
                        STEP4_FADE_OUT_FLAGS,
                        0,
                    )?;
                    self.fade.replace(0, effect)?;
                }
                self.set_transition_sub_state(2);
            }
            2 => {
                if self.transition_fade_working() == 1 {
                    return Ok(());
                }
                if self.script_file_busy() {
                    return Ok(());
                }
                self.clock_environment.scripts_halted = false;
                if let (Some(interpreter), Some(assets)) =
                    (interpreter.as_deref_mut(), assets.as_deref_mut())
                {
                    let mut host = super::WorldHost {
                        world: self,
                        assets,
                    };
                    let outcome = interpreter.set_script_number(&mut host, 1, 1, 0, 0, 0.0)?;
                    self.set_transition_sub_state(if outcome.failed { 4 } else { 3 });
                } else {
                    self.set_transition_sub_state(4);
                }
            }
            3 => {
                // Holds until the reserved script STARTS.
                if interpreter.as_deref().is_some_and(clock_script_active) {
                    self.set_transition_sub_state(4);
                }
            }
            4 => {
                self.clock_environment.camera_halted = false;
                self.clock_environment.scripts_halted = false;

                self.restore_clock_time_environment();

                if let Some(saved) = self.clock_environment.saved_map_halt.take() {
                    self.map.animation.set_halt(saved, 0xff);
                }
                if let Some(assets) = assets.as_deref_mut() {
                    let current_map = self.map.slots.slots()[0].map;
                    let destination = self
                        .persons
                        .get(self.policy.current_character)
                        .map_or(0, |person| person.map);
                    if destination != 0 && destination != current_map {
                        self.entry_context.set_map(current_map);
                        self.background_load(
                            assets,
                            crate::commands::request::RequestOrigin {
                                tick: self.tick,
                                slot: 0,
                                mode: 3,
                                script: 0,
                            },
                            crate::background::BackgroundLoad {
                                slot: STEP4_CHANGE_MAP_SLOT as u8,
                                map: u32::from(destination),
                                option: false,
                            },
                        )?;
                    } else {
                        let hero = u32::from(self.policy.current_character);
                        let pose = self
                            .actors
                            .find_any_variant(hero)
                            .and_then(|id| self.actors.get(id))
                            .map(|actor| {
                                let position = actor.placement.position;
                                let posture = actor.placement.posture;
                                (
                                    [position.x, position.y, position.z, 1.0],
                                    [posture.pitch, posture.yaw, posture.roll, 0.0],
                                )
                            });
                        self.entry_context.set_map(current_map);
                        self.entry_context.set_stand(0);
                        self.entry_context
                            .set_saved(pose.map(|pose| pose.0), pose.map(|pose| pose.1));
                        let released = self.delete_background_data(STEP4_CHANGE_MAP_SLOT)?;
                        if released {
                            self.emit(super::SessionEvent::MapReleased {
                                tick: self.tick,
                                slot: STEP4_CHANGE_MAP_SLOT,
                            });
                        }
                        // A same-map time change retains the current resource,
                        // including raw data that has not been attached yet.
                        // The ordinary map transition will attach it again.
                        if self.swap_background_with_scripts(
                            STEP4_CHANGE_MAP_SLOT,
                            false,
                            assets,
                            interpreter.as_deref_mut(),
                        )? {
                            self.map.displayed = None;
                            self.map.animation.detach();
                            self.map.object_animation.clear();
                            self.camera_system.reset_scene_objects();
                        }
                    }
                }
                if interpreter.is_some() {
                    self.persons.requested_refresh = true;
                }
                self.set_transition_sub_state(5);
            }
            5 => {
                if transition.load_hold > 0 {
                    if let Some(record) = self.map.time_transition.as_mut() {
                        record.load_hold = record.load_hold.saturating_sub(1);
                    }
                    return Ok(());
                }
                if self.script_file_busy() {
                    return Ok(());
                }

                self.map.world_clock.set_time(
                    0,
                    TimeFields {
                        day: -1,
                        hour: i32::from(transition.target_hour),
                        minute: i32::from(transition.target_minute),
                        second: 0,
                        frame: 0,
                    },
                );
                let advanced = add_one_day(self.map.world_clock.counter(0));
                self.map.world_clock.set_counter(0, advanced);
                let tick = self.tick;
                if let Some(record) = self.map.time_transition.as_mut() {
                    record.applied_tick = Some(tick);
                }
                self.set_transition_sub_state(6);
            }
            6 => {
                if self.persons.requested_refresh || self.persons.rebuild_stage != 0 {
                    return Ok(());
                }
                self.set_transition_sub_state(7);
            }
            7 => {
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    // These loops execute once.
                    interpreter.flags.set(270, true);
                    interpreter.flags.set(921, true);
                }

                let result = super::map_change::change_map(
                    self,
                    STEP4_CHANGE_MAP_SLOT,
                    STEP4_CHANGE_MAP_FLAGS,
                );
                if matches!(result, super::map_change::ChangeMapResult::Started) {
                    self.set_transition_sub_state(8);
                } else {
                    self.note_once_dynamic(
                        format!("session.clock.transition_reload_map_refused:{result:?}"),
                        "session.clock.transition_reload_map_refused",
                        format!(
                            "Time transition state 7 could not reload map slot {STEP4_CHANGE_MAP_SLOT} with flags {STEP4_CHANGE_MAP_FLAGS}: {result:?}. The saved environment is discarded and the transition proceeds to state 9. A cutscene session may have no map staged in slot 1."
                        ),
                        Some(0xc5),
                    );
                    self.restore_clock_actor_halts();
                    self.set_transition_sub_state(9);
                }
            }
            8 => {
                let state = self.map.transition.map_or(0, |transition| transition.state);
                if state < 6 {
                    return Ok(());
                }
                // Scene-environment destruction restores surviving actors.
                self.restore_clock_actor_halts();
                if let Some(assets) = assets.as_deref_mut() {
                    self.request_field_hero(assets)?;
                }
                self.set_transition_sub_state(9);
            }
            9 => {
                if let Some(assets) = assets.as_deref_mut() {
                    if !self.finish_field_hero(assets)? {
                        return Ok(());
                    }
                }
                if self.field_active
                    && let Some(assets) = assets.as_deref_mut()
                {
                    self.preload_field_party_weapons(assets)?;
                }
                self.set_transition_sub_state(10);
            }
            10 => {
                if super::loading::characters_loading(self, 0x3ff)
                    || self.map.transition.is_some()
                    || self
                        .map
                        .slots
                        .slots()
                        .iter()
                        .any(|slot| slot.status & 3 != 0)
                {
                    return Ok(());
                }

                if transition.mode == 1 {
                    self.set_transition_sub_state(12);
                } else {
                    // Release 800/1's authored polling loop only after
                    // the new map and all its actors are ready.
                    if let Some(interpreter) = interpreter.as_deref_mut() {
                        interpreter.flags.set(324, true);
                    }
                    self.set_transition_sub_state(11);
                }
            }
            11 => {
                if interpreter.as_deref().is_some_and(clock_script_active) {
                    return Ok(());
                }
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    interpreter.flags.set(324, false);
                }
                self.set_transition_sub_state(12);
            }
            12 => {
                if let Some(assets) = assets.as_deref_mut() {
                    self.preload_field_battle(assets)?;
                }
                if transition.mode == 3 {
                    let effect = crate::fade::ColorFade::new(
                        STEP4_FADE_IN_START,
                        0,
                        STEP4_FADE_FRAMES,
                        STEP4_FADE_IN_FLAGS,
                        0,
                    )?;
                    self.fade.replace(0, effect)?;
                }
                // Clear the application request mode.
                self.application.flags_174 &= !0x0c;
                // Successful state 12 completion clears fast.
                self.model_resources.set_fast(false);

                self.restore_clock_actor_halts();
                self.clock_environment = TimeTransitionEnvironment::default();
                self.map.time_transition = None;
            }
            other => {
                self.note(
                    Severity::Error,
                    "session.clock.transition_state_invalid",
                    format!(
                        "Time transition reached invalid state {other}; expected a state from 0 through 12. The transition is abandoned to prevent an indefinite wait."
                    ),
                    Some(0xc5),
                );
                self.restore_clock_time_environment();
                if let Some(saved) = self.clock_environment.saved_map_halt.take() {
                    self.map.animation.set_halt(saved, 0xff);
                }
                self.restore_clock_actor_halts();
                self.clock_environment = TimeTransitionEnvironment::default();
                self.map.time_transition = None;
            }
        }
        Ok(())
    }

    fn set_transition_sub_state(&mut self, next: u8) {
        if let Some(transition) = self.map.time_transition.as_mut() {
            transition.sub_state = next;
        }
    }

    fn transition_fade_working(&self) -> u8 {
        self.fade.get(0).map_or(0, crate::fade::ColorFade::working) & 3
    }
}

fn clock_script_active(interpreter: &crate::interpreter::Interpreter) -> bool {
    interpreter.slots().iter().any(|slot| {
        slot.live()
            && slot.mode() == 1
            && slot.script_number == 1
            && slot.defaults.character == 0
            && slot.defaults.variant == 0
    })
}

#[cfg(test)]
#[path = "../../tests/unit/world/clock/transition_tests.rs"]
mod transition_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/clock/helpers.rs"]
mod test_helpers;
