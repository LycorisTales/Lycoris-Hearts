/// Only known native inputs belong here. None means the caller has no
/// qualified owner for that field in this Run, not that the native bit is clear.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PauseGate {
    pub app_flags_176: Option<u8>,
    pub app_flags_177: Option<u8>,
    /// True iff the installed movie manager has a nonzero +0x4C word.
    /// A null manager and a present zero word both answer false.
    pub movie_active_4c: Option<bool>,
    pub app_flags_174: Option<u8>,
    pub app_pending_1ac: Option<bool>,
    /// True iff the installed background has nonzero (+0x14E8 & 0x3F).
    /// A null background and present zero bits both answer false.
    pub background_mode_low6: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PauseAdmission {
    Denied,
    Allowed,
    Unknown,
}

impl PauseGate {
    #[must_use]
    pub fn admission(self) -> PauseAdmission {
        if self.app_flags_176.is_some_and(|flags| flags & 0x20 == 0)
            || self.app_flags_177.is_some_and(|flags| flags & 0x02 != 0)
            || self.movie_active_4c == Some(true)
            || self.app_flags_174.is_some_and(|flags| flags & 0x0c != 0)
            || self.app_pending_1ac == Some(true)
            || self.background_mode_low6 == Some(true)
        {
            return PauseAdmission::Denied;
        }
        if self.app_flags_176.is_some()
            && self.app_flags_177.is_some()
            && self.movie_active_4c.is_some()
            && self.app_flags_174.is_some()
            && self.app_pending_1ac.is_some()
            && self.background_mode_low6.is_some()
        {
            PauseAdmission::Allowed
        } else {
            PauseAdmission::Unknown
        }
    }
}

/// The exact IEEE-754 word at Radi+0x178, zero in the native BSS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScriptPauseFloat {
    bits: u32,
}

impl ScriptPauseFloat {
    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self { bits }
    }

    #[must_use]
    pub const fn bits(self) -> u32 {
        self.bits
    }

    /// Returns the gate result so Unknown can become a strict SC21 gap.
    /// Denied and unknown writes leave the native word untouched.
    pub fn command_1f(&mut self, operand_bits: u32, gate: PauseGate) -> PauseAdmission {
        let admission = gate.admission();
        if admission == PauseAdmission::Allowed {
            self.bits = operand_bits;
        }
        admission
    }

    #[must_use]
    pub fn is_pause_bit_4(self, gate: PauseGate) -> Option<bool> {
        if f32::from_bits(self.bits) == 0.0 {
            return Some(false);
        }
        match gate.admission() {
            PauseAdmission::Denied => Some(false),
            PauseAdmission::Allowed => Some(true),
            PauseAdmission::Unknown => None,
        }
    }

    #[must_use]
    pub fn pause_mask(self, gate: PauseGate) -> Option<u32> {
        let flags = gate.app_flags_177?;
        let mut mask =
            if flags & 0x0c != 0 { 2 } else { 0 } | if flags & 0x80 != 0 { 8 } else { 0 };
        let requested = flags & 0x40 != 0;
        let timed = f32::from_bits(self.bits) != 0.0;
        if requested || timed {
            match gate.admission() {
                PauseAdmission::Denied => {}
                PauseAdmission::Allowed => {
                    if requested {
                        mask |= 1;
                    }
                    if timed {
                        mask |= 0x10;
                    }
                }
                PauseAdmission::Unknown => return None,
            }
        }
        Some(mask)
    }

    pub fn watcher_tick(&mut self, sync: f32) {
        let next = f32::from_bits(self.bits) - sync;
        self.bits = if next < 0.0 { 0 } else { next.to_bits() };
    }
}

impl super::World {
    pub(crate) fn native_pause_gate(&self) -> PauseGate {
        PauseGate {
            app_flags_176: self
                .application
                .installed
                .then_some(self.application.flags_176),
            app_flags_177: Some(self.system_parameters.app_flags_177()),
            movie_active_4c: Some(self.movie.state().state_4c),
            app_flags_174: if self.map.time_transition.is_some() {
                Some(self.application.flags_174 | 4)
            } else {
                self.application
                    .installed
                    .then_some(self.application.flags_174)
            },
            app_pending_1ac: self
                .application
                .installed
                .then_some(self.application.pending_1ac),
            background_mode_low6: Some(self.background_mode_low6() != 0),
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/script_pause/tests.rs"]
mod tests;
