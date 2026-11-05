//! Portable retained picture media shared by host AA and CPersistence saves.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PreparedStamp {
    pub tick: u64,
    pub identity: [u8; 32],
}

/// No GPU addresses, epochs, host window sizes or adapter objects cross a save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub(crate) struct PersistenceMediaState {
    /// None retains CPersistence+97's uninitialized state. An initialized
    /// history is always the native128x256 PSMCT32 image, even when disabled.
    pub history: Option<Vec<u8>>,
    /// The CPersistence restart count this +97 state belongs to; a later
    /// InitializePersist (USA 2B5A40) makes the next Draw initialise.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub restarts: u32,
}
fn is_zero(value: &u32) -> bool {
    *value == 0
}
impl PersistenceMediaState {
    pub fn new(history: Option<Vec<u8>>) -> Result<Self, String> {
        let state = Self {
            history,
            restarts: 0,
        };
        state.validate()?;
        Ok(state)
    }
    /// The history as the pass holds it, under its adopted restart count.
    pub fn from_pass(
        pass: &crate::persistence_pass::PersistencePass,
        history: Option<Vec<u8>>,
    ) -> Result<Self, String> {
        let mut state = Self::new(history)?;
        state.restarts = pass.restarts();
        Ok(state)
    }
    pub fn validate(&self) -> Result<(), String> {
        match &self.history {
            Some(bytes) if bytes.len() != 128 * 256 * 4 => {
                Err("native persistence history has an invalid extent".into())
            }
            _ => Ok(()),
        }
    }
}

/// CPersistence belongs to the ordinary presentation path. The stamp
/// identifies the already completed Draw: restoring that picture composites
/// without another capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersistenceDrawMediaState {
    /// Movies may own the display after the last scene Draw. The CPU save cut
    /// advances independently while these pixels and their origin stay held.
    pub cut_tick: u64,
    pub prepared: PreparedStamp,
    pub pixels: PersistenceMediaState,
}
impl PersistenceDrawMediaState {
    pub fn validate(&self, target: u64) -> Result<(), String> {
        if self.cut_tick != target
            || self.prepared.tick > target
            || self.prepared.identity == [0; 32]
        {
            return Err("persistence media does not name the saved prepared picture".into());
        }
        self.pixels.validate()
    }
}

#[cfg(test)]
#[path = "../tests/unit/picture_media/tests.rs"]
mod tests;
