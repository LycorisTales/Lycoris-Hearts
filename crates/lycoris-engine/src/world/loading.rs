pub const LOADING_BITS: [&str; 16] = [
    "vibration data",
    "dialogue data",
    "primitive textures",
    "character models",
    "character animations",
    "background",
    "sound data",
    "character actions",
    "event scripts",
    "primitive animation files",
    "schedule list",
    "reserved (never clears)",
    "reserved (never clears)",
    "reserved (never clears)",
    "reserved (never clears)",
    "storage queue",
];

pub const LOADING_BIT_BACKGROUND: u32 = 5;

pub const LOADING_BITS_RESERVED: std::ops::RangeInclusive<u32> = 11..=14;

/// The vibration loading check is global: the player's exact low-bit read
/// state 2 or the data centre's vibration file's read bits 3 hold. Playing,
/// paused, decoded-owned state 1 and raw-ready file 4 are separate states.
pub(super) fn vibration_loading(world: &super::World) -> bool {
    world.vibration.player.load_flags & 3 == 2
        || world.vibration_sources.global_file_status & 3 != 0
}

/// The talk's loading check reads all four dialogue files, then PAF 3.
/// The primitive file managers are global, including before battle entry.
pub(super) fn dialogue_loading(world: &super::World) -> bool {
    world.talk_resources.is_loading(-1)
        || world.application.talk_paf_slot3_loading() == Some(true)
        || (world.battle.sources.pafs.contains_key(&3)
            && !world.battle.sources.ready_pafs.contains(&3))
}

/// The texture loading check holds through raw-ready 4 until attachment.
/// Script texture admission is synchronous; these retained requests own its
/// async preparation boundary, regardless of the current scene mode.
pub(super) fn textures_loading(world: &super::World) -> bool {
    world
        .battle
        .sources
        .textures
        .keys()
        .any(|slot| !world.battle.sources.ready_textures.contains(slot))
}

/// The PAF loading check tests read bits 3, including the shared talk PAF 3.
pub(super) fn pafs_loading(world: &super::World) -> bool {
    world.application.talk_paf_slot3_loading() == Some(true)
        || world
            .battle
            .sources
            .pafs
            .keys()
            .any(|slot| !world.battle.sources.ready_pafs.contains(slot))
}

/// The schedule list loading check tests read bits 3 of the whole file-185
/// image, else of each lazy list; with neither present it answers idle. The
/// session's schedule assets are read synchronously, so once installed no
/// list read is in flight. Without them this session cannot answer.
pub(super) fn schedule_list_loading(world: &super::World) -> Option<bool> {
    world.persons.assets.as_ref().map(|_| false)
}

/// The sound loading check reads the sound system's file slots. Its manager's
/// current task and live music/SE are not loading predicates.
pub(super) fn sound_loading(world: &super::World) -> Option<bool> {
    let loading = match &world.audio.native_bgm {
        Some(owner) => owner.sound_loading(),
        None => world
            .audio
            .title_sound_observation
            .map(|view| view.sound_loading),
    };
    loading.map(|loading| world.audio.sound_bank_loading() || loading)
}

/// The animation loading check queries the same character and data centre
/// managers in field, battle and return scripts. File status 4 is raw-ready;
/// only its low two read bits hold. Actor attachment remains a separate gate.
pub(super) fn animations_loading(world: &super::World) -> bool {
    world.actors.iter().any(|actor| {
        if actor.shared_model_load.unwrap_or(0) & 0x03fc != 0 {
            return true;
        }
        // Each equipment identity associated with an ordinary person is
        // checked too, using the full 0x03FF mask. This is a packed-identity
        // relation, not the attachment tree.
        if actor.number < 0x131 {
            let owner = (actor.number << 8) & 0x0fff_ff00;
            return world.actors.iter().any(|equipment| {
                equipment.packed & 0x0fff_ff00 == owner
                    && (equipment.shared_model_load.unwrap_or(0) & 0x03ff != 0
                        || world
                            .action_bindings
                            .get(&equipment.id)
                            .is_some_and(|binding| binding.pending))
            });
        }
        false
    }) || world
        .model_resources
        .animations()
        .iter()
        .any(|node| node.file.status & 3 != 0)
}

/// The loading subsystem for one mask index.
#[must_use]
pub fn loading_bit(bit: u32) -> &'static str {
    LOADING_BITS
        .get(bit as usize)
        .copied()
        .unwrap_or("undocumented")
}

/// How many rows of type-2 history one session keeps. A session that installs
/// more type-2 waits than this counts the rest instead of growing without
/// bound; no shipped event comes close.
pub const MAX_WAITS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LoadingWait {
    pub flags: u16,

    pub first_tick: u64,
    /// The last Run this mask was checked on.
    pub last_tick: u64,

    pub settled_tick: Option<u64>,
    /// Runs this wait held, the Runs it cost the script. **This is the number
    /// a report quotes**: in the game it is a disc read, and here it is
    /// whatever [`crate::world::PlaybackPolicy`] says.
    pub hold_runs: u32,
    /// Bits answered by owned readiness or reserved-bit behavior.
    pub owned_bits: u16,
    /// Bits that were treated as clear because no host owns the field, not
    /// because a subsystem answered idle.
    pub policy_settled_bits: u16,
    /// Bits still held on the last check.
    pub held_bits: u16,
}

impl LoadingWait {
    #[must_use]
    pub fn bit_names(&self) -> Vec<(u32, &'static str)> {
        (0..16u32)
            .filter(|bit| self.flags & (1 << bit) != 0)
            .map(|bit| (bit, loading_bit(bit)))
            .collect()
    }
}

/// Every type-2 wait this session has seen, open and closed.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LoadingWaits {
    waits: Vec<LoadingWait>,

    pub checks: u64,
    /// Runs the script was held by a type-2 wait, summed over every wait.
    pub hold_runs: u64,
    /// Rows past [`MAX_WAITS`] that were counted instead of kept.
    pub dropped: u64,
}

impl LoadingWaits {
    pub fn retained_bytes(&self) -> usize {
        self.waits.capacity() * std::mem::size_of::<LoadingWait>()
    }

    /// Every recorded wait, oldest first.
    #[must_use]
    pub fn waits(&self) -> &[LoadingWait] {
        &self.waits
    }

    /// Record identity lives with the wait, never with its changing mask.
    /// Accounting is bounded, but reaching the cap cannot affect duration.
    pub fn record_wait(
        &mut self,
        progress: &mut crate::wait::LoadingProgress,
        tick: u64,
        flags: u16,
        residual: u16,
        owned_bits: u16,
        policy_settled_bits: u16,
    ) {
        self.checks = self.checks.saturating_add(1);
        if flags == 0 {
            return;
        }
        if !progress.accounting_started {
            progress.accounting_started = true;
            if self.waits.len() < MAX_WAITS {
                progress.accounting_row = Some(self.waits.len());
                self.waits.push(LoadingWait {
                    flags,
                    first_tick: tick,
                    last_tick: tick,
                    ..LoadingWait::default()
                });
            } else {
                self.dropped = self.dropped.saturating_add(1);
            }
        }
        if residual != 0 && progress.last_held_tick != Some(tick) {
            progress.last_held_tick = Some(tick);
            progress.held_runs = progress.held_runs.saturating_add(1);
            self.hold_runs = self.hold_runs.saturating_add(1);
        }
        let Some(wait) = progress
            .accounting_row
            .and_then(|index| self.waits.get_mut(index))
        else {
            return;
        };
        wait.last_tick = tick;
        wait.owned_bits |= owned_bits;
        wait.policy_settled_bits |= policy_settled_bits;
        wait.held_bits = residual;
        wait.hold_runs = progress.held_runs;
        if residual == 0 {
            wait.settled_tick = Some(tick);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/loading/tests.rs"]
mod tests;
