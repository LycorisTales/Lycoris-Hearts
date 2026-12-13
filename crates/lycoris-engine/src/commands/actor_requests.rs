use super::actor_semantics::{ActorRef, NodeName};
use crate::movement::ConnectParams;
use crate::placement::Vector3;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AttributeWrite {
    /// Byte offset inside the block.
    pub offset: u16,
    pub value: AttributeValue,

    pub indirect: bool,
}

/// What an [`AttributeWrite`] stores.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AttributeValue {
    F32(f32),
    U16(u16),
    /// A read-modify-write of a bit field: `x = (x & !(mask << shift)) |
    /// (value << shift)`.
    Field {
        shift: u8,
        mask: u8,
        value: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WalkCollisionOverride {
    /// Walk record +0C.
    pub radius: f32,
    /// Walk record +10.
    pub half_x: f32,
    /// Walk record +14.
    pub half_z: f32,

    pub resetup: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AttributeSetup {
    pub actor: ActorRef,
    /// The argument word, the script slot's first handler operand.
    pub flags: u32,

    pub through_clone_when_present: bool,
    /// The block writes, in the handler's order.
    pub writes: Vec<AttributeWrite>,
    pub walk: Option<WalkCollisionOverride>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AutoRateChannel {
    ColorRate,

    Transparent,

    Scale,

    PaletteMorph,

    Visibility,
}

/// A channel's endpoint: one lane or three.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AutoRateValue {
    Scalar(f32),
    Vector(Vector3),
}

/// One `Play*Anim` call.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AutoRatePlay {
    pub channel: AutoRateChannel,

    pub with_child: bool,

    pub flags: u32,
    /// The `int` second parameter, where the channel has one.
    pub mode: Option<u8>,

    pub duration: f32,
    /// The optional start value, present when the group's bit 0 is set.
    pub from: Option<AutoRateValue>,
    pub to: AutoRateValue,

    pub palette: Option<u32>,
    pub name: NodeName,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AutoRateStop {
    pub channel: AutoRateChannel,
    pub with_child: bool,

    pub mode: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AutoRateAction {
    Play(AutoRatePlay),
    Stop(AutoRateStop),
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LifeTrigger {
    Timer {
        #[serde(alias = "seconds")]
        frames: f32,
    },

    While {
        character: (u32, u32),

        condition: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LifeTriggerEntry {
    /// The bit of the mask word this element came from.
    pub bit: u8,
    pub trigger: LifeTrigger,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LifeController {
    pub actor: ActorRef,
    /// Despite its name, this is the any/all selector, not a delete inhibit.
    /// True means all conditions must settle; false means any. The decoder
    /// keeps argument bit 4 here for command 0x35.
    pub inhibit_delete: bool,
    /// The mask word; bits 5-31 name no arm and consume no operand.
    pub mask: u32,

    pub triggers: Vec<LifeTriggerEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChrEffectKind {
    Tail,

    Mosaic,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TailObjectParam {
    pub zero: u32,

    pub extra: Option<(u32, u32)>,

    pub width: u32,

    pub length: u32,

    pub colour_a: u32,

    pub colour_b: u32,

    pub kind: u8,

    pub reserved: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TailSettings {
    pub enabled: Option<bool>,

    pub virtual_9c: Option<bool>,

    pub no_draw: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MosaicSettings {
    pub level: Option<u8>,

    pub field_27c: Option<f32>,

    pub field_26c: Option<f32>,

    pub field_270: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ChrEffect {
    CreateTail {
        id: u16,
        nodes: [NodeName; 2],
        param: TailObjectParam,
    },

    CreateMosaic {
        id: u16,
        name: NodeName,

        level: u8,
    },

    Delete {
        kind: ChrEffectKind,
        id: u16,
    },

    ClearTailPoints {
        id: u16,
    },
    /// Family 1's common settings, applied to every matching object.
    TailSettings {
        id: u16,
        settings: TailSettings,
    },
    /// Family 2's common settings, applied to every matching object.
    MosaicSettings {
        id: u16,
        settings: MosaicSettings,
    },

    SetSecondRecordFlag {
        value: bool,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CaptureOperation {
    Connect {
        target: (u32, u32),
        name: NodeName,
    },

    Release {
        restore_node: bool,
    },
    /// Any other selector: the field writes stand and nothing else runs.
    None,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CaptureSetup {
    pub actor: ActorRef,

    pub index: u8,

    pub node: NodeName,

    pub offset: Vector3,

    pub offset_flag: bool,

    pub posture: Option<Vector3>,

    pub posture_flag: bool,

    pub extra_flag: bool,
    pub operation: CaptureOperation,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FallControl {
    FallStart { params: [f32; 4] },

    Land,

    JumpDown { speed: f32 },

    SetInertiaMove { velocity: [f32; 3], flag: bool },

    FallStartDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ConnectTarget {
    Character { character: (u32, u32) },

    Map,

    Camera,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ConnectRotate {
    /// `0`: nothing.
    None,

    Target,

    Stop,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MoveConnect {
    pub actor: ActorRef,

    pub connect_type: u8,

    pub control: u16,
    /// Absent for connect type 0 and `0xFF`.
    pub target: Option<ConnectTarget>,

    pub name: Option<NodeName>,

    pub capture_offset: Option<Vector3>,

    pub reset: bool,
    /// [`ConnectParams::init`] with the operand writes applied. Read it with
    /// [`Self::written`]: a lane that is not written carries the **default**,
    /// which is the live value only when [`Self::reset`] is true.
    pub params: ConnectParams,
    /// Which lanes the control bits actually stored.
    pub written: ConnectWrites,
    /// Control bits 12-13.
    pub rotate: ConnectRotate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ConnectWrites {
    pub angle_x: bool,

    pub angle_y: bool,

    pub rate_b: bool,

    pub limit_a: bool,

    pub speed_b: bool,

    pub limit_b: bool,

    pub offset: bool,

    pub field_152: bool,
}

// ---------------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------------

/// One semantic record from a handler whose callee the world executor does not
/// own yet.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ActorRequest {
    AttributeSetup(AttributeSetup),

    AutoRate {
        actor: ActorRef,
        actions: Vec<AutoRateAction>,
    },

    LifeController(LifeController),

    ChrEffect {
        actor: ActorRef,
        actions: Vec<ChrEffect>,
    },

    Capture(CaptureSetup),

    FallControl {
        actor: ActorRef,
        request: FallControl,
    },

    MoveConnect(MoveConnect),

    CharacterFlag {
        actor: ActorRef,
        bit: u8,
        set: bool,
    },
}
