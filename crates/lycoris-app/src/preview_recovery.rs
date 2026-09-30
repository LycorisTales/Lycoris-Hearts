//! Explicit host recovery for an unsupported field owner. This is Preview
//! policy, not an emulation of the native battle/return process.
use lycoris_engine::{accuracy::AccuracyPolicy, normal_save::SaveGame, world::World};

#[derive(Debug)]
pub(crate) struct PreviewFieldRecovery {
    pub tick: u64,
    pub map: Option<u32>,
    pub sequence: u64,
    pub state: Result<SaveGame, String>,
}

#[cfg(test)]
#[path = "../tests/unit/preview_recovery/tests.rs"]
mod tests;

impl PreviewFieldRecovery {
    pub fn battle_boundary(world: &World, previous_sequence: u64) -> Option<Self> {
        if world.policy.accuracy != AccuracyPolicy::Preview
            || world.battle_transition.sequence == previous_sequence
            || world.battle_transition.last_request.is_none()
        {
            return None;
        }
        Some(Self {
            tick: world.tick(),
            map: world.map.displayed,
            sequence: world.battle_transition.sequence,
            state: world
                .capture_normal_save()
                .map_err(|error| error.to_string()),
        })
    }

    pub fn context(&self) -> String {
        format!(
            "mode=preview code=WG10 tick={} map={:?} operation=battle-transition sequence={}",
            self.tick, self.map, self.sequence
        )
    }
}
