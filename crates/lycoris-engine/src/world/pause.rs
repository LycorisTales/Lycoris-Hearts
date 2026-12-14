//! The application pause latch and the scene's independent pause display.
//!
//! The scene samples Start before its Run reads the pause state. The scene
//! counter is an outer Run counter: gameplay clocks stop, but the sign still
//! selects a new atlas frame every four Runs.
use super::script_pause::{PauseAdmission, PauseGate};

pub const FULL_MASTER_VOLUME: u16 = 0x3fff;
pub const PAUSED_MASTER_VOLUME: u16 = 0x17ff;

/// The sprite submitted by the most recently completed outer Run. The pause
/// step selects this frame before incrementing the scene counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PauseSprite {
    pub frame: u8,
}

impl PauseSprite {
    #[must_use]
    pub const fn source_uv(self) -> [u16; 2] {
        [((self.frame as u16 & 3) << 7) + 1, 65]
    }

    pub fn fold_digest(self, fold: &mut dyn FnMut(u32)) {
        fold(u32::from(self.frame));
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PauseTransition {
    #[default]
    Unchanged,
    Entered,
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PauseStep {
    pub mask: u32,
    pub transition: PauseTransition,
    pub admission: PauseAdmission,
}

impl PauseStep {
    /// The scene update skips every gameplay manager for any nonzero pause
    /// state. The application watcher and IOP audio remain live.
    #[must_use]
    pub const fn holds_simulation(self) -> bool {
        self.mask != 0
    }
}

/// The scene's pause mask, counter and last rendered sign, kept in
/// checkpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PauseState {
    pub last_mask: u32,
    pub counter: u32,
    pub master_volume_word: u16,
    sprite: Option<PauseSprite>,
}

impl Default for PauseState {
    fn default() -> Self {
        Self {
            last_mask: 0,
            counter: 0,
            master_volume_word: FULL_MASTER_VOLUME,
            sprite: None,
        }
    }
}

impl PauseState {
    #[must_use]
    pub const fn holds_simulation(self) -> bool {
        self.last_mask != 0
    }

    #[must_use]
    pub const fn snapshot(self) -> Option<PauseSprite> {
        self.sprite
    }

    #[must_use]
    pub fn is_pristine(self) -> bool {
        self == Self::default()
    }

    pub fn fold_digest(self, fold: &mut dyn FnMut(u32)) {
        fold(self.last_mask);
        fold(self.counter);
        fold(u32::from(self.master_volume_word));
        fold(self.sprite.map_or(0, |sprite| u32::from(sprite.frame) + 1));
    }

    fn scene_run(&mut self, mask: u32, flags_177: u8) -> PauseTransition {
        let transition = match (self.last_mask == 0, mask == 0) {
            (true, false) => PauseTransition::Entered,
            (false, true) => PauseTransition::Exited,
            _ => PauseTransition::Unchanged,
        };
        self.sprite = None;
        if mask == 0 {
            self.counter = 0;
            if transition == PauseTransition::Exited {
                self.master_volume_word = FULL_MASTER_VOLUME;
            }
        } else {
            // Only the first scene entry, with manual cause 1 and no cause 8,
            // requests the global 0x17FF master-volume word.
            if transition == PauseTransition::Entered && mask & 1 != 0 && flags_177 & 0x80 == 0 {
                self.master_volume_word = PAUSED_MASTER_VOLUME;
            }
            // The storage warning (flag3) precedes the manual sign branch;
            // debug cause8 also suppresses the sign. Neither invents a sign.
            if mask & 1 != 0 && flags_177 & 0x88 == 0 {
                self.sprite = Some(PauseSprite {
                    frame: ((self.counter >> 2) & 3) as u8,
                });
            }
            self.counter = self.counter.wrapping_add(1);
        }
        self.last_mask = mask;
        transition
    }
}

/// The Start toggle: unpausing is unconditional after the input gate; pausing
/// is allowed only by the pause gate. Preserve every other bit.
fn start_toggle(flags_177: u8, gate: PauseGate) -> u8 {
    // Reset, storage backpressure and debug pause keep the scene out of the
    // Start branch. The storage owner clears bit 2 before this call when its
    // queue can progress.
    if flags_177 & 0x86 != 0 {
        return flags_177;
    }
    if flags_177 & 0x40 != 0 {
        flags_177 & !0x40
    } else if gate.admission() == PauseAdmission::Allowed {
        flags_177 | 0x40
    } else {
        flags_177
    }
}

impl super::World {
    /// The later scene callback asks again after the mode transition,
    /// without toggling Start or replaying the pause entry effects.
    pub(crate) fn scene_pause_mask(&self) -> u32 {
        let gate = self.native_pause_gate();
        let flags = self.system_parameters.app_flags_177();
        // Independent system causes are known even when the manual and timed
        // causes cannot be determined. Do not infer an allowed gate.
        self.script_pause.pause_mask(gate).unwrap_or({
            (if flags & 0x0c != 0 { 2 } else { 0 }) | (if flags & 0x80 != 0 { 8 } else { 0 })
        })
    }

    /// Call once at the scene boundary, after the outer watcher/input
    /// latch and before gameplay phases. Start is a pressed edge, never held.
    /// When the lifecycle state cannot say whether pausing is allowed, the
    /// request is left unchanged; the result exposes this so a caller can
    /// report that the application state is unavailable.
    pub fn run_native_pause(&mut self, start_pressed: bool) -> PauseStep {
        let gate = self.native_pause_gate();
        let mut flags = self.system_parameters.app_flags_177();
        if start_pressed {
            flags = start_toggle(flags, gate);
            self.system_parameters =
                super::system_parameters::SystemParameterState::from_app_flags_177(flags);
        }
        let gate = self.native_pause_gate();
        let admission = gate.admission();
        let mask = self.scene_pause_mask();
        let transition = self.in_game_pause.scene_run(mask, flags);
        let vibration = match transition {
            PauseTransition::Entered => self.vibration.pause(true),
            PauseTransition::Exited => self.vibration.pause(false),
            PauseTransition::Unchanged => Ok(Vec::new()),
        };
        if let Err(error) = vibration {
            self.refuse_accuracy("MA01", &format!("native scene vibration pause: {error}"));
        }
        PauseStep {
            mask,
            transition,
            admission,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/pause/tests.rs"]
mod tests;
