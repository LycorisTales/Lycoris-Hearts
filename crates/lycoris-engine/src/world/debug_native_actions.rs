//! Debug step2_99 callbacks with native persistent and transient state owners.
//! Evidence: inventory/pause-debug-2026-10-01/debug-helper-evidence.md.
use super::{
    World,
    clock::{DAY_TICKS, HOUR_TICKS, MINUTE_TICKS, SECOND_TICKS, TimeParts, TimeTransition},
};
use crate::debug_actions::{DebugClockComponent, DebugMenuCommand, PROCESSING_STATUS_FLAG};
use std::io;

const WALK_FREELY: u64 = 1 << 10;
const AVOID_ENEMIES: u64 = 1 << 13;
const SHOW_ALL_FRIENDS: u64 = 1 << 44;

impl World {
    pub(crate) fn apply_debug_native_action(
        &mut self,
        _interpreter: &mut crate::interpreter::Interpreter,
        command: DebugMenuCommand,
    ) -> io::Result<()> {
        match command {
            DebugMenuCommand::ToggleWalkFreely => {
                self.debug_runtime.native_flags ^= WALK_FREELY;
            }
            DebugMenuCommand::ToggleAvoidEnemies => {
                self.debug_runtime.native_flags ^= AVOID_ENEMIES;
            }
            DebugMenuCommand::ToggleShowAllFriends => {
                self.debug_runtime.native_flags ^= SHOW_ALL_FRIENDS;
            }
            DebugMenuCommand::SetClockComponent { component, value } => {
                let maximum = match component {
                    DebugClockComponent::Day => 364,
                    DebugClockComponent::Hour => 23,
                    DebugClockComponent::Minute | DebugClockComponent::Second => 59,
                };
                if !(0..=maximum).contains(&value) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "debug clock component exceeds its native menu range",
                    ));
                }
                let mut parts = self.debug_clock_parts();
                match component {
                    DebugClockComponent::Day => parts.day = value,
                    DebugClockComponent::Hour => parts.hour = value,
                    DebugClockComponent::Minute => parts.minute = value,
                    DebugClockComponent::Second => parts.second = value,
                }
                // FuncKameSetRadiTime470440 replaces clock0 with the four
                // staged fields. It drops sub-second ticks and does not call
                // FuncHoshiAdjustSchedule; that is a separate menu item.
                self.map.world_clock.counters[0] = parts
                    .day
                    .wrapping_mul(DAY_TICKS)
                    .wrapping_add(parts.hour.wrapping_mul(HOUR_TICKS))
                    .wrapping_add(parts.minute.wrapping_mul(MINUTE_TICKS))
                    .wrapping_add(parts.second.wrapping_mul(SECOND_TICKS));
                self.publish_debug_clock_config();
            }
            DebugMenuCommand::SetTimeRunning(running) => {
                // FuncKushiTimerOff458D40/On458D10 call the config setter
                // with index=-1. Bit29 selects exactly one running bit.
                self.map.world_clock.set_running(-1, running);
                self.publish_debug_clock_config();
            }
            DebugMenuCommand::StartNewDay => {
                // FuncHoshiSetNewDay454B00 writes only cfg+848/+849 and
                // app+174 bits2..3. The ordinary field Step2 consumes them.
                if let Some(seed) = self.session_seed.as_mut() {
                    let transition = seed.state.config.target_time()[2];
                    seed.state.config.set_target_time(0, 1, transition);
                }
                self.application.flags_174 = (self.application.flags_174 & !0x0c) | 0x0c;
                if let Some(transition) = self.map.time_transition.as_mut() {
                    transition.mode = 3;
                    transition.target_hour = 0;
                    transition.target_minute = 1;
                } else {
                    self.map.time_transition = Some(TimeTransition {
                        mode: 3,
                        target_hour: 0,
                        target_minute: 1,
                        step: 2,
                        sub_state: 0,
                        started_tick: self.tick(),
                        applied_tick: None,
                        load_hold: 0,
                    });
                }
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "debug command belongs to another native callback owner",
                ));
            }
        }
        Ok(())
    }

    /// FuncKameGetRadiTime470530 reads clock0 regardless of selected clock.
    /// Its divisions are unsigned, including for an imported high-bit value.
    pub(crate) fn debug_clock_parts(&self) -> TimeParts {
        let ticks = self.map.world_clock.counters[0] as u32;
        TimeParts {
            day: (ticks / DAY_TICKS as u32) as i32,
            hour: (ticks / HOUR_TICKS as u32 % 24) as i32,
            minute: (ticks / MINUTE_TICKS as u32 % 60) as i32,
            second: (ticks / SECOND_TICKS as u32 % 60) as i32,
            frame: (ticks % SECOND_TICKS as u32) as i32,
        }
    }

    /// CGame::Run3B9A70..3B9B4C emits this only outside ordinary Step2.
    /// Its second number is the substep times100 plus Background+14E8 low6.
    pub(crate) fn debug_processing_field_step(&self) -> Option<(u32, u32)> {
        if !self.field_active
            || self.debug_runtime.native_flags & PROCESSING_STATUS_FLAG == 0
            || self.system_parameters.app_flags_177() & 0x80 != 0
        {
            return None;
        }
        // Armed Step2 clock requests have not changed the CGame main step.
        // The existing transition owners retain the native Step3/4 fields.
        let (step, substep) = if let Some(transition) = self
            .map
            .time_transition
            .filter(|transition| transition.step != 2)
        {
            (transition.step, transition.sub_state)
        } else if let Some(transition) = self.field_transition {
            (3, transition.state)
        } else {
            return None;
        };
        let background_mode = self.background_mode_low6()?;
        Some((
            u32::from(step),
            u32::from(substep) * 100 + u32::from(background_mode & 0x3f),
        ))
    }

    fn publish_debug_clock_config(&mut self) {
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state.config.set_world_clock(self.map.world_clock);
        }
    }

    pub(crate) fn debug_native_snapshot_flags(&self) -> (bool, bool, bool) {
        (
            self.debug_walk_freely(),
            self.debug_avoid_enemies(),
            self.debug_show_all_friends(),
        )
    }

    pub(crate) fn debug_walk_freely(&self) -> bool {
        self.debug_runtime.native_flags & WALK_FREELY != 0
    }

    pub(crate) fn debug_avoid_enemies(&self) -> bool {
        self.debug_runtime.native_flags & AVOID_ENEMIES != 0
    }

    pub(crate) fn debug_show_all_friends(&self) -> bool {
        self.debug_runtime.native_flags & SHOW_ALL_FRIENDS != 0
    }

    /// InitFrendData3E15FC..161C forces displayed dictionary state2. Native
    /// RefrectFrendData3E13F8..1400 skips reflection while this flag is set.
    pub(crate) fn debug_friend_dictionary_state(&self, state: u8) -> u8 {
        if self.debug_show_all_friends() {
            2
        } else {
            state
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/debug_native_actions/tests.rs"]
mod tests;
