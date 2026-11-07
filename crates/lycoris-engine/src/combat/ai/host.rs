//! Typed boundary between the retail ComThink VM and the battle's plugin owners.

use crate::rng::EngineRandom;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AiGlobals {
    pub hero: Option<u32>,
    pub battle_frames: f32,
    pub battle_script: u16,
    pub radiata_clock: u32,
    pub map: u16,
    pub deleted_by_team: [u32; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AiLastAdInfo {
    pub other: Option<u32>,
    /// Native AD+4 owner, used ahead of AD+0 for rear-hit weakness.
    pub owner: Option<u32>,
    pub value: i32,
    pub kind: u8,
    pub time: f32,
    pub extra: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiAttackChoice {
    pub id: i16,
    pub category: u8,
    pub level: u8,
    pub cure_mask: u16,
}

/// Values from the source-backed `CBtlAttackSelectInfo`, not guessed actions.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiAttackSelect {
    pub entries: Vec<AiAttackChoice>,
    /// Low-byte effect IDs visited by InitParameter's complete parameter walk,
    /// before attack class/combination exclusion (USA 0x386850).
    pub analyze_effects: Vec<u8>,
    pub counts: [u8; 6],
    pub composition: u8,
    pub heal_hp: [u8; 2],
    pub heal_others: [u8; 2],
    pub can_volty: u8,
    pub cure_self: [u16; 2],
    pub cure_others: [u16; 2],
}

impl Default for AiAttackSelect {
    /// USA ClearMember 0x386680, also called by the Param401 constructor.
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            analyze_effects: Vec::new(),
            counts: [0; 6],
            composition: 3,
            heal_hp: [0; 2],
            heal_others: [0; 2],
            can_volty: 0,
            cure_self: [0; 2],
            cure_others: [0; 2],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiTactics {
    pub id: u8,
    pub target: Option<u32>,
}

/// A factual snapshot at the time a command reads the battle plugins.
/// `yaw` is in radians; positions/radius retain the native world units.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AiCharacter {
    pub handle: u32,
    pub slot: u16,
    pub team: u8,
    pub leader: bool,
    pub attach_status: u8,
    pub live: bool,
    pub effect: bool,
    pub targetable: bool,
    pub sucking: bool,
    pub status: u8,
    pub switched: bool,
    pub can_first_attack: bool,
    pub can_chain_attack: bool,
    pub forbid_miracle: bool,
    pub formation_member: bool,
    pub formation_position: u8,
    pub active_formation: u16,
    pub hp: i32,
    pub hp_max: i32,
    pub defence: i32,
    pub ailment: u8,
    pub position: [f32; 3],
    pub yaw: f32,
    pub radius: f32,
    pub target: Option<u32>,
    pub cure_target: Option<u32>,
    pub tactics: Option<AiTactics>,
    pub eternal_tactics: Option<u8>,
    pub once_tactics: Option<u8>,
    pub tactics_starting: bool,
    pub decoy_time: Option<f32>,
    pub comthink_controlled: bool,
    pub weak_triggers: [u8; 4],
    pub modeling_type: u8,
    pub attack_select: Option<AiAttackSelect>,
    pub last_attack: Option<AiLastAdInfo>,
    pub last_damage: Option<AiLastAdInfo>,
    pub down_count: f32,
    pub damage_chain: u32,
    pub guard_chain: u32,
    pub navigator_active: bool,
}

impl AiCharacter {
    pub fn number(&self) -> u16 {
        self.handle as u16
    }

    pub fn instance(&self) -> u8 {
        (self.handle >> 16) as u8
    }

    pub fn hp_fraction(&self) -> f32 {
        if self.hp_max == 0 {
            0.0
        } else {
            self.hp as f32 / self.hp_max as f32
        }
    }

    pub fn ailment_mask(&self) -> u32 {
        if self.ailment == 0 {
            0
        } else {
            1u32.wrapping_shl(u32::from(self.ailment - 1))
        }
    }

    /// USA `IsCanComThinkTargetBtlCharacter` (0x3D57B0).
    /// Its byte-versus-0x200 ailment comparison never rejects a byte value.
    /// The true argument additionally excludes sucking and down characters.
    pub fn can_think_target(&self, exclude_disabled: bool) -> bool {
        self.attach_status >= 4
            && self.targetable
            && (!exclude_disabled || (!self.sucking && self.status != 10))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum AiStatusParam {
    HpPercent = 0,
    CharacterNumber = 1,
    AilmentMask = 2,
    VoltyPercent = 3,
    Volty = 4,
    LastAttackKind = 5,
    AttackComposition = 6,
    HasCategoryThree = 7,
    CanTactics = 8,
    CanFormation = 9,
    CanVolty = 10,
    CanGuard = 11,
    CanHealSelf = 12,
    CureSelfMask = 13,
    CanHealOthers = 14,
    CureOthersMask = 15,
    CharacterSpecific = 16,
    DownCount = 17,
    IsMoving = 18,
    OffHeight = 19,
    SenderTimer = 20,
    ChainNumber = 21,
    DamageGuardRate = 22,
    DamageAttackRate = 23,
    GuardAttackRate = 24,
    TacticsStarting = 25,
    StandNumber = 26,
    ActiveFormation = 27,
    FormationCount = 28,
    EscapeDirection = 29,
}

impl AiStatusParam {
    pub fn from_id(id: i32) -> Option<Self> {
        Some(match id {
            0 => Self::HpPercent,
            1 => Self::CharacterNumber,
            2 => Self::AilmentMask,
            3 => Self::VoltyPercent,
            4 => Self::Volty,
            5 => Self::LastAttackKind,
            6 => Self::AttackComposition,
            7 => Self::HasCategoryThree,
            8 => Self::CanTactics,
            9 => Self::CanFormation,
            10 => Self::CanVolty,
            11 => Self::CanGuard,
            12 => Self::CanHealSelf,
            13 => Self::CureSelfMask,
            14 => Self::CanHealOthers,
            15 => Self::CureOthersMask,
            16 => Self::CharacterSpecific,
            17 => Self::DownCount,
            18 => Self::IsMoving,
            19 => Self::OffHeight,
            20 => Self::SenderTimer,
            21 => Self::ChainNumber,
            22 => Self::DamageGuardRate,
            23 => Self::DamageAttackRate,
            24 => Self::GuardAttackRate,
            25 => Self::TacticsStarting,
            26 => Self::StandNumber,
            27 => Self::ActiveFormation,
            28 => Self::FormationCount,
            29 => Self::EscapeDirection,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AiStatusContext {
    pub sender_timer: f32,
    pub combo_branch_taken: bool,
    pub formation_damage_chains: Option<u32>,
    pub formation_guard_chains: Option<u32>,
    pub navigator_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AiStandPosition {
    pub position: [f32; 3],
    pub yaw: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AiLocalFacts {
    pub cure_target: Option<u32>,
    pub decoy_time: Option<f32>,
    pub weak_triggers: [u8; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AiHostQuery {
    StatusParam {
        character: u32,
        param: AiStatusParam,
        context: AiStatusContext,
    },
    StandPosition {
        number: u16,
    },
    CanArrange {
        position: [f32; 3],
        yaw: f32,
    },
    NearestLandscape,
    IsAilmentEffective {
        ailment: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AiHostAnswer {
    Status([i32; 2]),
    Stand(Option<AiStandPosition>),
    Boolean(bool),
    NearestPoint(Option<[f32; 3]>),
}

/// Each variant corresponds to a real action/param/movement plugin call.
/// The host returns the native call result (negative means action refused).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AiAction {
    StopAllMove,
    StopNavigator,
    StopMove,
    StopRotate,
    MoveToCharacter {
        target: u32,
        mode: i8,
        distance: f32,
        angle: f32,
        flags: u32,
    },
    MoveToPoint {
        point: [f32; 3],
        mode: i8,
        distance: f32,
        angle: f32,
        flags: u32,
    },
    MoveToFormation {
        mode: i8,
        distance: f32,
        flags: u32,
    },
    MoveDirection {
        mode: i8,
        distance: f32,
        angle: f32,
        flags: u32,
    },
    Attack {
        id: i32,
        target: Option<u32>,
    },
    MagicCharge {
        level: u8,
        target: Option<u32>,
    },
    Pray {
        level: u8,
    },
    VoltyBreak,
    Provoke,
    RotateToCharacter {
        target: u32,
        angle: f32,
    },
    RotateToDirection {
        angle: f32,
        force: bool,
    },
    Switch,
    GetUp,
    BackStep,
    FakeDown {
        pitch: f32,
        yaw: f32,
        kind: u8,
    },
    SetFakeDeath(bool),
    SetTarget(Option<u32>),
    SetCureTarget(Option<u32>),
    Guard {
        direction: i32,
    },
    SendTactics {
        id: u8,
        first: Option<u32>,
        second: Option<u32>,
    },
    RemoveTactics {
        id: u32,
    },
    StartFormation {
        id: u16,
    },
    FlyingHeight {
        height: f32,
        range: f32,
    },
    FlyingSpeed(f32),
    SuitableDistance(f32),
    CureHp {
        character: u32,
        amount: i32,
        display: bool,
    },
    SetAilment {
        character: u32,
        ailment: u8,
        duration: f32,
    },
    NavigatorSefaid,
}

/// No query or emission silently substitutes an invented normal result.
/// An unavailable source or unsupported plugin call must return an error.
pub trait ComThinkHost {
    /// Publish current engine-owned fields before reading character snapshots.
    /// This lets the world borrow the running VM independently of its plugins.
    fn publish_ai_state(&mut self, actor: u32, state: AiLocalFacts);
    /// Drain TacticsReceive's native engine+A4 bit while the world has lent
    /// out this VM. The event scan reads it after target-change callbacks.
    fn take_tactics_received(&mut self, _actor: u32) -> io::Result<bool> {
        Ok(false)
    }
    /// USA Process+0x974 runs an installed navigator before guard refresh.
    fn process_navigator(&mut self, actor: u32) -> io::Result<()>;
    fn random(&mut self) -> &mut EngineRandom;
    fn globals(&self) -> AiGlobals;
    /// Return attached battle shells in their native `CCharacter` pool order.
    fn characters(&self) -> Vec<AiCharacter>;
    fn character(&self, handle: u32) -> Option<AiCharacter> {
        self.characters().into_iter().find(|c| c.handle == handle)
    }
    fn event_value(&self, index: u8) -> io::Result<i32>;
    fn event_flag(&self, index: u16) -> io::Result<bool>;
    fn action(&mut self, actor: u32, action: AiAction) -> io::Result<i32>;
    fn query(&mut self, actor: u32, query: AiHostQuery) -> io::Result<AiHostAnswer>;
}
