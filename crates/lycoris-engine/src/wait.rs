use lycoris_core::{DiagnosticEvent, GameBuild, Severity};

pub const TRIGGER_SLOTS: usize = 8;

/// Default for [`crate::world::PlaybackPolicy::unresolved_host_triggers_hold`].
/// Settling an unanswered wait is reported playback policy, not engine behavior.
pub const DEFAULT_UNRESOLVED_HOST_TRIGGERS_HOLD: bool = false;

/// The native fields of `RVTC_DATA`, plus host-only per-record progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TriggerRecord {
    /// Byte `+0`. Zero is the free marker, never a type.
    pub kind: u8,

    pub argument: u8,
    /// Halfword `+2`.
    pub flags: u16,
    /// Word `+4`. For type 1 the engine decrements it in place.
    pub payload: u32,
    /// Host-only preview/accounting state, not native RVTC_DATA bytes.
    /// Kept per record for equal masks, replacement and checkpoint restoration.
    pub loading: LoadingProgress,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LoadingProgress {
    pub held_runs: u32,
    pub last_held_tick: Option<u64>,
    pub accounting_row: Option<usize>,
    pub accounting_started: bool,
}

impl LoadingProgress {
    /// Rechecking one record in a Run does not consume another preview Run.
    pub fn prior_hold_runs(self, tick: u64) -> u32 {
        self.held_runs
            .saturating_sub(u32::from(self.last_held_tick == Some(tick)))
    }
}

impl TriggerRecord {
    pub fn non_blocking(self) -> bool {
        self.argument & 0x40 != 0
    }

    pub fn character(self) -> (u16, u8) {
        (self.payload as u16, (self.payload >> 16) as u8)
    }

    pub fn script_query(self) -> ScriptQuery {
        ScriptQuery {
            script: match self.payload as u16 {
                0xffff => None,
                script => Some(script),
            },
            mode: match (self.payload >> 16) as u8 {
                0xff => None,
                mode => Some(mode),
            },
            selector: (self.payload >> 24) as u8,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharacterWaitPredicates {
    pub main_animation: Option<bool>,
    pub movement: Option<bool>,
    pub status_bit_one: Option<bool>,
    pub transparent_rate: Option<bool>,
    pub colour_rate: Option<bool>,
    pub visibility_rate: Option<bool>,
    pub drawn_particles: Option<bool>,
    pub sub_animation: Option<bool>,
}

#[must_use]
pub fn character_wait_pending(flags: u16, predicates: CharacterWaitPredicates) -> Option<bool> {
    character_wait_pending_with(flags, |flag| match flag {
        0x0001 => predicates.main_animation,
        0x0100 => predicates.sub_animation,
        0x0002 => predicates.movement,
        0x0004 | 0x0008 => predicates.status_bit_one,
        0x0010 => predicates.transparent_rate,
        0x0020 => predicates.colour_rate,
        0x0040 => predicates.visibility_rate,
        0x0080 => predicates.drawn_particles,
        _ => unreachable!(),
    })
}

/// Query type-6 arms in the console's branch order, stopping at the first
/// pending predicate. A host must not read a later owner after an earlier arm
/// returned pending: those reads can have diagnostics or mutable side effects.
/// Unknown answers are retained until all later arms have been checked,
/// because a later known-active arm still proves the wait is pending.
#[must_use]
pub fn character_wait_pending_with(
    flags: u16,
    mut query: impl FnMut(u16) -> Option<bool>,
) -> Option<bool> {
    let mut unresolved = false;
    for flag in [
        0x0001, 0x0100, 0x0002, 0x0004, 0x0008, 0x0010, 0x0020, 0x0040, 0x0080,
    ] {
        if flags & flag == 0 {
            continue;
        }
        match query(flag) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unresolved = true,
        }
    }
    if unresolved { None } else { Some(false) }
}
/// The decoded form of a type-7 record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScriptQuery {
    pub script: Option<u16>,
    pub mode: Option<u8>,
    /// `0xFF` means "wait while any slot matches"; otherwise the wait holds
    /// while a search starting at `selector - 1` still finds slot `selector`.
    pub selector: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TriggerKind {
    pub kind: u8,
    pub name: &'static str,
    /// Whether this port decides the wait itself rather than asking the host.
    pub resolved_here: bool,
}

const KINDS: &[TriggerKind] = &[
    TriggerKind {
        kind: 0x00,
        name: "none",
        // The table's entry 0 is the shared `daddu v0, zero, zero` return the
        // whole function settles through, not the dispatcher.
        resolved_here: true,
    },
    TriggerKind {
        kind: 0x01,
        name: "timer",
        resolved_here: true,
    },
    TriggerKind {
        kind: 0x02,
        name: "loading mask",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x03,
        name: "fade",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x04,
        name: "dialogue",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x05,
        name: "camera motion",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x06,
        name: "character state",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x07,
        name: "script still running",
        resolved_here: true,
    },
    TriggerKind {
        kind: 0x08,
        name: "pad vibration sequence",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x09,
        name: "map change / time transition",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x0a,
        name: "background animation",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x0b,
        name: "movie playback",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x0c,
        name: "primitive animation",
        resolved_here: false,
    },
    TriggerKind {
        kind: 0x0d,
        name: "sound",
        resolved_here: false,
    },
];

/// The row for a trigger type, when the jump table has one.
pub fn kind_info(kind: u8) -> Option<TriggerKind> {
    KINDS.iter().copied().find(|row| row.kind == kind)
}

/// Every documented trigger type, in type order.
pub fn kinds() -> &'static [TriggerKind] {
    KINDS
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CheckOutcome {
    /// `true` = still waiting, the engine's own sense.
    pub waiting: bool,
    pub diagnostic: Option<DiagnosticEvent>,
}

impl CheckOutcome {
    pub fn settled() -> Self {
        Self {
            waiting: false,
            diagnostic: None,
        }
    }
    pub fn waiting() -> Self {
        Self {
            waiting: true,
            diagnostic: None,
        }
    }
}

pub trait TriggerHost {
    fn search_script_slot(&self, query: ScriptQuery, start: i32) -> Option<usize>;
    /// Every type this port does not resolve. Returning `None` means "the host
    /// does not own this subsystem", which becomes a diagnostic plus the
    /// explicit [`Self::unresolved_host_triggers_hold`] policy choice.
    fn check(&mut self, record: TriggerRecord) -> Option<bool> {
        let _ = record;
        None
    }

    fn check_mut(&mut self, record: &mut TriggerRecord) -> Option<bool> {
        self.check(*record)
    }

    /// Policy when [`Self::check`] cannot answer. `true` retains the pending
    /// record; `false` settles it. Neither choice establishes engine readiness.
    fn unresolved_host_triggers_hold(&self) -> bool {
        DEFAULT_UNRESOLVED_HOST_TRIGGERS_HOLD
    }
}

fn unresolved(record: TriggerRecord, hold: bool) -> DiagnosticEvent {
    let info = kind_info(record.kind);
    DiagnosticEvent {
        severity: Severity::Warning,
        code: "script.trigger.unresolved".to_owned(),
        message: format!(
            "trigger type {:#04x} ({}) flags {:#06x} has no owner in this session. PlaybackPolicy::unresolved_host_triggers_hold \
             is {hold}, so the wait is {}; the engine readiness answer remains unavailable",
            record.kind,
            info.map_or("undocumented", |info| info.name),
            record.flags,
            if hold { "held" } else { "settled" },
        ),
        build: GameBuild::Debug,
        source: None,
        event: None,
        script: None,
        opcode: Some(0x03),
        tick: None,
    }
}

pub fn checking(record: &mut TriggerRecord, sync: f32, host: &mut dyn TriggerHost) -> CheckOutcome {
    match record.kind {
        0x00 => CheckOutcome::settled(),
        0x01 => {
            let remaining = f32::from_bits(record.payload) - sync;
            record.payload = remaining.to_bits();
            CheckOutcome {
                waiting: remaining > 0.0,
                diagnostic: None,
            }
        }
        0x07 => {
            let query = record.script_query();
            let waiting = if query.selector == 0xff {
                host.search_script_slot(query, -1).is_some()
            } else {
                host.search_script_slot(query, i32::from(query.selector) - 1)
                    == Some(usize::from(query.selector))
            };
            CheckOutcome {
                waiting,
                diagnostic: None,
            }
        }

        kind if usize::from(kind) >= KINDS.len() => CheckOutcome::settled(),
        _ => match host.check_mut(record) {
            Some(waiting) => CheckOutcome {
                waiting,
                diagnostic: None,
            },
            None => {
                let hold = host.unresolved_host_triggers_hold();
                CheckOutcome {
                    waiting: hold,
                    diagnostic: Some(unresolved(*record, hold)),
                }
            }
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WaitState {
    /// Nothing pending.
    Idle = 0,

    PendingNonBlocking = 1,

    Blocked = 2,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WaitReport {
    pub state: WaitState,

    pub cleared: Vec<usize>,

    pub holding: Vec<(usize, TriggerRecord)>,
    pub diagnostics: Vec<DiagnosticEvent>,
}

pub fn waiting(
    records: &mut [Option<TriggerRecord>; TRIGGER_SLOTS],
    sync: f32,
    host: &mut dyn TriggerHost,
) -> WaitReport {
    let mut state = WaitState::Idle;
    let mut cleared = Vec::new();
    let mut holding = Vec::new();
    let mut diagnostics = Vec::new();
    for index in 0..TRIGGER_SLOTS {
        // `lbu v0, 0(s1); bne v0, zero` — a zero type byte is a free record and
        // contributes result 0, it does not end the scan.
        let Some(record) = records.get_mut(index).and_then(Option::as_mut) else {
            continue;
        };
        if record.kind == 0 {
            continue;
        }
        let outcome = checking(record, sync, host);
        if let Some(diagnostic) = outcome.diagnostic {
            diagnostics.push(diagnostic);
        }
        if outcome.waiting {
            holding.push((index, *record));
            if state != WaitState::Blocked {
                state = if record.non_blocking() {
                    WaitState::PendingNonBlocking
                } else {
                    WaitState::Blocked
                };
            }
        } else if let Some(slot) = records.get_mut(index) {
            *slot = None;
            cleared.push(index);
        }
    }
    WaitReport {
        state,
        cleared,
        holding,
        diagnostics,
    }
}
