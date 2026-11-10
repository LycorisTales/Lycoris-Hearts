use super::actor_requests::{
    ActorRequest, AttributeSetup, AttributeValue, AttributeWrite, AutoRateAction, AutoRateChannel,
    AutoRatePlay, AutoRateStop, AutoRateValue, CaptureOperation, CaptureSetup, ChrEffect,
    ChrEffectKind, ConnectRotate, ConnectTarget, ConnectWrites, FallControl, LifeController,
    LifeTrigger, LifeTriggerEntry, MosaicSettings, MoveConnect, TailObjectParam, TailSettings,
    WalkCollisionOverride,
};
use crate::{
    complement::{Command23, SwitchRequest},
    head_look::{HeadLookCommand, HeadLookRequest, LookTarget},
    movement::{
        ConnectParams, MoveControlRequest, PointBufferRequest, PostureController, StraightParams,
        VibrationParams, decode_move_control, decode_move_pause, decode_point_buffer, float_to_u32,
        move_posture_flags, posture_controller, straight_set_param, vibration_set_param,
    },
    placement::{PositionSource, Vector3},
};
use std::io;

// ---------------------------------------------------------------------------
// 1. Inputs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedArgs<'a> {
    pub opcode: u8,
    /// Header bits 16-23, `$a3`.
    pub argument: u8,

    pub operand_count: u8,
    /// The operand words in stream order, the header word already consumed.
    pub operands: &'a [u32],
    /// `SCR_DATA+0x10`.
    pub default_character: u16,
    /// `SCR_DATA+0x12`.
    pub default_variant: u16,
    /// `SCR_DATA+0x14`, present only when `SCR_DATA+0x00` bit 7 is set.
    pub object_name: Option<[u8; 16]>,
}

impl DecodedArgs<'_> {
    pub fn first_word(&self) -> usize {
        usize::from(self.argument & 1 != 0)
    }

    fn word(&self, index: usize) -> io::Result<u32> {
        self.operands.get(index).copied().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "opcode {:#04x} reads operand word {index}; only {} follow the header",
                    self.opcode,
                    self.operands.len()
                ),
            )
        })
    }

    fn character_id(&self) -> io::Result<(u32, u32)> {
        if self.argument & 1 == 0 {
            return Ok((
                u32::from(self.default_character),
                u32::from(self.default_variant),
            ));
        }
        let word = self.word(0)?;
        Ok((word & 0xFFFF, (word >> 16) & 0xFF))
    }

    fn second_character_id(&self, index: usize, bit: u8) -> io::Result<((u32, u32), usize)> {
        if self.argument & bit == 0 {
            return Ok((
                (
                    u32::from(self.default_character),
                    u32::from(self.default_variant),
                ),
                index,
            ));
        }
        let word = self.word(index)?;
        Ok((((word & 0xFFFF), (word >> 16) & 0xFF), index + 1))
    }

    /// Command_2d's secondary character keeps `word >> 16` unmasked
    /// (USA2D1A2C rotate, 2D20B4 option) before GetAbstractionCharacterNumber.
    fn second_character_id_unmasked(
        &self,
        index: usize,
        bit: u8,
    ) -> io::Result<((u32, u32), usize)> {
        if self.argument & bit == 0 {
            return self.second_character_id(index, bit);
        }
        let word = self.word(index)?;
        Ok((((word & 0xFFFF), word >> 16), index + 1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AbstractionEntry {
    pub code: u32,
    pub number: u32,
    pub variant: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActorView {
    pub index: u16,

    pub number: u32,

    pub packed: u32,

    pub flags_0a: u8,

    pub handler: bool,

    pub parent: bool,

    pub parent_node: bool,

    pub anim: bool,

    pub move_class: bool,

    pub rotate_class: bool,

    pub option_class: bool,

    pub collision_class: bool,
    /// The display sub-manager (index 16) holds a record for this slot.
    pub display_record: bool,
    /// The auto-rate sub-manager (index 7) holds a record for this slot.
    pub auto_rate_record: bool,

    pub animation_speed_record: bool,

    pub collision_override: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BackgroundView {
    pub kind: u16,

    pub scene: bool,
}

/// Everything the actor handlers read out of the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldView<'a> {
    /// The live slots, in slot-index order.
    pub actors: &'a [ActorView],
    pub background: BackgroundView,
    /// Abstraction rows; see [`AbstractionEntry`].
    pub abstraction: &'a [AbstractionEntry],
    /// Calling SCR_DATA, required for number zero, local character handles
    /// 9953..9962, and variant-byte references 200..239. The pure handler
    /// resolves each character operand at its native call point.
    pub script_characters: Option<(
        &'a crate::defaults::ScriptDefaults,
        &'a crate::event_values::ScriptValues,
    )>,

    pub current_character: u16,

    pub armour_type: Option<u8>,

    /// `[gpCharaManager+0x54]`: the person records, present once the person
    /// manager is initialized.
    pub persons: Option<&'a crate::person::PersonManager>,
    /// `CRadiApp::ProcessTaskReady(4) == 4`: the battle task is running.
    pub battle: bool,
}

impl WorldView<'_> {
    /// Command20 USA2D4334..2D43EC: outside battle, a person (number below
    /// 0x131, variant 0) whose record names a schedule list (`+0x7C`) keeps
    /// its own action set.
    fn person_schedule_owns_action(&self, number: u32, variant: u32) -> bool {
        number < 0x131
            && variant == 0
            && !self.battle
            && self
                .persons
                .and_then(|persons| persons.get(number as u16))
                .is_some_and(|person| person.list != 0)
    }

    /// CCharacterManager::GetEmptyCharaID 280FB0 over the live slots: the
    /// first variant at or above `initial` that no live `number` holds.
    fn empty_variant(&self, number: u32, initial: u32) -> u32 {
        let mut slots = Vec::new();
        for actor in self.actors {
            let index = usize::from(actor.index);
            if slots.len() <= index {
                slots.resize(
                    index + 1,
                    crate::character_lookup::CharacterIdentity::default(),
                );
            }
            slots[index] = crate::character_lookup::CharacterIdentity {
                number: actor.number,
                packed: actor.packed,
            };
        }
        crate::character_lookup::empty_variant(&slots, number, initial, 0xFF, Ok).unwrap_or(initial)
    }

    pub fn resolve(&self, number: u32, variant: u32) -> io::Result<(u32, u32)> {
        // Equipment rows are owned results, including native misses (0,0).
        // An absent row is an unresolved/failed lookup, never a raw actor ID.
        // This check runs only where a handler actually decodes a character
        // operand, not for unrelated words that happen to contain 9950.
        if matches!(number, 9950..=9952) && !self.abstraction.iter().any(|row| row.code == number) {
            return Err(io::Error::other("unresolved equipment character reference"));
        }
        if let Some((defaults, values)) = self.script_characters {
            return Ok(crate::abstraction::character(
                number,
                variant,
                defaults,
                values,
                |code| {
                    if code == 0x26ac {
                        Ok(u32::from(self.current_character))
                    } else {
                        self.abstraction
                            .iter()
                            .find(|row| row.code == code)
                            .map(|row| row.number)
                            .ok_or_else(|| io::Error::other("unowned common character"))
                    }
                },
                |code| {
                    self.abstraction
                        .iter()
                        .find(|row| row.code == code)
                        .map(|row| (row.number, row.variant))
                        .ok_or_else(|| io::Error::other("unowned external character"))
                },
            )
            .unwrap_or((number, variant)));
        }

        if number == 0x26AC {
            return Ok((u32::from(self.current_character), variant));
        }
        Ok(self
            .abstraction
            .iter()
            .find(|entry| entry.code == number)
            .map_or((number, variant), |entry| (entry.number, entry.variant)))
    }

    pub fn find(&self, number: u32, variant: u32) -> Option<ActorRef> {
        if number == 0 {
            return None;
        }
        // GetCharacterClass2 USA 280EF0..280EFC: a number of 9900 or more
        // (signed) goes through the global GetAbstractionCharacterNumber
        // 2A88F0 again before the search; 2A88F0 maps 9900..9911 only and
        // leaves every other number as it is.
        let number = match number as i32 {
            0x26AC => u32::from(self.current_character),
            9901..=9911 => self
                .abstraction
                .iter()
                .find(|row| row.code == number)
                .map_or(number, |row| row.number),
            _ => number,
        };
        self.actors
            .iter()
            .find(|actor| actor.number == number && actor.packed & 0xFF == variant & 0xFF)
            .map(|actor| ActorRef {
                index: actor.index,
                number: actor.number,
                variant: actor.packed & 0xFF,
            })
    }

    fn actor(&self, target: ActorRef) -> Option<&ActorView> {
        self.actors.iter().find(|actor| actor.index == target.index)
    }
}

/// A resolved live character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActorRef {
    pub index: u16,
    pub number: u32,
    pub variant: u32,
}

/// A node-name selector, the three-way `(selector) & 3` every attach, detach,
/// persistence, particle, effect and rotate arm shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NodeName {
    None,
    /// Selector 1: sixteen bytes inline in the operand stream.
    Inline([u8; 16]),
    /// Selector 2 with `SCR_DATA+0x00` bit 7 set: `SCR_DATA+0x14`.
    Default([u8; 16]),
}

// ---------------------------------------------------------------------------
// 2. Outputs
// ---------------------------------------------------------------------------

/// A sub-mode this port has not transcribed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Unimplemented {
    pub opcode: u8,
    pub mode: SubMode,
}

impl std::fmt::Display for Unimplemented {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "opcode {:#04x} {} is not transcribed",
            self.opcode, self.mode
        )
    }
}

impl From<Unimplemented> for io::Error {
    fn from(value: Unimplemented) -> Self {
        io::Error::new(io::ErrorKind::Unsupported, value.to_string())
    }
}

/// Where a sub-mode selector came from, and what it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SubMode {
    /// The handler has no selector; nothing in it is transcribed.
    Whole,
    /// `(argument >> shift) & mask`.
    Argument { shift: u8, mask: u8, value: u8 },
    /// `(operands[word] >> shift) & mask`.
    Operand {
        word: usize,
        shift: u8,
        mask: u32,
        value: u32,
    },
}

impl std::fmt::Display for SubMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Whole => write!(formatter, "the whole handler"),
            Self::Argument { shift, mask, value } => write!(
                formatter,
                "sub-mode (argument >> {shift}) & {mask:#x} == {value}"
            ),
            Self::Operand {
                word,
                shift,
                mask,
                value,
            } => write!(
                formatter,
                "sub-mode (word {word} >> {shift}) & {mask:#x} == {value}"
            ),
        }
    }
}

/// Which live object a write lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Target {
    Character(ActorRef),
    /// The display sub-manager's record for this slot (index 16).
    DisplayRecord(ActorRef),

    Anim(ActorRef),

    Option(ActorRef),

    Rotate(ActorRef),
    /// The collision sub-manager record.
    Collision(ActorRef),

    AnimSpeedDiffer(ActorRef),

    EventLeaveManager,

    ScriptSlot,
    /// The application bytes at `Radi+offset`; Command20 writes +0x175 bit 0.
    UserConfig,
}

/// The value a field write stores.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FieldValue {
    /// A read-modify-write of one bit, `x = (x & !(1 << bit)) | (v << bit)`.
    Bit {
        bit: u8,
        set: bool,
    },
    U8(u8),
    U32(u32),
    F32(f32),
    /// A four-lane quad store.
    Vec4([f32; 4]),

    CopyFrom(u16),
    /// `sq zero` / `sw zero`.
    Zero,
}

/// One field write.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FieldWrite {
    pub target: Target,
    /// The byte offset inside the target object.
    pub offset: u16,
    pub value: FieldValue,
}

/// A script error with its diagnostic location and error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EngineFail {
    /// The diagnostic location reported by the handler.
    pub line: u32,
    /// The reported error code.
    pub code: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ModellingSelector {
    /// The operand's low byte, used verbatim.
    Literal(u8),

    FromPersonalData(Option<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DataCentrePriority {
    /// `(short)(word >> 16) > 0` — load at that priority.
    Load(i32),

    LoadLowest,

    Release(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubAnimationRequest {
    /// `+0x00` low 24 bits.
    pub index: u32,
    /// `+0x03`, the animation-set slot, already decremented by one.
    pub slot: u8,
    /// `+0x04 & 0xFFFF`.
    pub behaviour: u16,
    /// `+0x08`.
    pub repeats: i32,
    /// `+0x0C`.
    pub start_frame: f32,
    /// `+0x10`.
    pub end_frame: f32,
    /// `+0x14`.
    pub play_speed: f32,
    /// `+0x18`.
    pub blend: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnimDatCopies {
    /// Bit 1 **and** `SCR_DATA+0x00` bit 7: `strncpy(block+0x44,
    /// SCR_DATA+0x14, 16)`.
    pub object_name: bool,
    /// Bit 2: `memcpy(block+0x1C, SCR_DATA+0x34, 40)` — the ten slot locals,
    /// event values 1000-1009, become the clip's event floats.
    pub event_floats: bool,
    /// Bit 3: the two quads `SCR_DATA+0x60`/`+0x70` into `block+0x60`/`+0x70`.
    pub slot_quads: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PositionRequest {
    /// The decoder's second parameter.
    pub source: PositionSource,
    /// Codes 0/1 and 2: the node name selector.
    pub name: NodeName,

    pub character: Option<(u32, u32)>,
    /// Code 3: the stand-position number.
    pub stand: Option<u32>,

    pub inline: Option<Vector3>,

    pub offset: Option<Vector3>,
    /// The offset mode itself, `0`, `1` or `2`.
    pub offset_mode: u8,

    pub ground_snap: bool,
    /// Operand words the decoder consumed.
    pub words: usize,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum RotateTarget {
    Vector(Vector3),

    Character {
        character: (u32, u32),
        name: NodeName,
        offset: Option<Vector3>,
    },

    MapObject {
        name: NodeName,
        offset: Option<Vector3>,
    },

    StandVector {
        stand: u32,
        offset: Option<Vector3>,

        rotate_offset: bool,
    },

    StandPosture {
        stand: u32,
    },

    Halt,

    CharacterDiffer {
        character: (u32, u32),
    },

    Posture([f32; 3]),

    SelfCharacter {
        character: (u32, u32),
    },

    None,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum RotatePostProcess {
    Product,

    None,

    MovePosture {
        /// [`crate::movement::move_posture_flags`] of the request flags.
        flags: u32,

        frames: f32,
        controller: PostureController,

        dead_to_euler: bool,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RotateRequest {
    pub target: RotateTarget,

    pub operation: u8,
    /// `(control >> 4) & 3`, the post-process selector.
    pub postprocess: u8,

    pub duration: f32,

    pub flags: u32,

    pub euler: [f32; 3],
}

/// A call the handler makes into another subsystem.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Call {
    CreateCharacter {
        number: u32,

        variant: u32,
        mask: u32,
    },

    SetEventValue {
        id: u32,
        value: i32,
    },

    GetEventValue {
        id: u32,
    },

    AutoRate {
        actor: ActorRef,
        actions: Vec<AutoRateAction>,
    },

    AttributeSetup {
        request: AttributeSetup,
    },

    ChrEffect {
        actor: ActorRef,
        actions: Vec<ChrEffect>,
    },

    LoadModelingData {
        actor: ActorRef,
        modelling: ModellingSelector,
        second: u8,

        attach: bool,
    },

    LoadActionData {
        actor: ActorRef,
        action: u16,
    },

    LoadAnimationData {
        actor: ActorRef,
        slot: u8,
        set: u16,
    },

    DataCentre {
        kind: DataCentreKind,
        character: u32,
        /// The low field of the operand: a byte for modelling, a halfword for
        /// the other three.
        id: u32,
        /// Modelling only: `(word >> 8) & 0xFF`.
        second: u8,
        priority: DataCentrePriority,
    },

    DeleteCharacter {
        actor: ActorRef,
        flags: u32,
    },

    DetachData {
        actor: ActorRef,
        mode: u32,
    },

    AttachData {
        actor: ActorRef,
        no_render: bool,
    },

    SetNoRenderFlag {
        actor: ActorRef,
        value: bool,
    },

    SetNoRenderFlagWithChild {
        actor: ActorRef,
        value: bool,
    },

    InhibitionCharacter {
        actor: ActorRef,
    },

    SetCharaCollisionAttribute {
        actor: ActorRef,
        mask: u32,
        value: u32,
    },

    SetCharacterAttribute {
        actor: ActorRef,
        index: u32,
        value: i32,
    },

    SetCollisionAttribute {
        actor: ActorRef,
        attribute: u32,
    },

    Animation {
        actor: ActorRef,
        request: SwitchRequest,
        copies: AnimDatCopies,
    },

    ClearEzMotion {
        actor: ActorRef,
    },

    SubAnimation {
        actor: ActorRef,
        request: SubAnimationRequest,
    },

    StopAnimation {
        actor: ActorRef,
        sub: bool,
    },

    PlaySpeed {
        actor: ActorRef,
        speed: f32,
    },
    /// Command24 sets98 immediately and C6 bit0 for the next admitted Main.
    AnimationFrame {
        actor: ActorRef,
        frame: f32,
    },
    /// Command24 rewrites both C4 differ bits, using91 for selector0.
    AnimationDiffer {
        actor: ActorRef,
        position: u8,
        rotation: u8,
    },

    PrecreateAnimation {
        actor: ActorRef,
        count: u8,
        mode: u8,
    },

    AttachParent {
        child: ActorRef,
        parent: ActorRef,
        name: NodeName,

        flags: u8,
    },

    AttachBackgroundParent {
        child: ActorRef,
        name: NodeName,

        flags: u8,
    },

    DetachParent {
        actor: ActorRef,
        flags: u32,
    },

    DetachBackgroundParent {
        actor: ActorRef,
        flags: u32,
    },

    /// The collision-record tail keyed on the handler's hierarchy parent
    /// (`[[chr+0x5C]+0x208]`) as the attach or detach left it. `attached`:
    /// Command_26 USA2D3708..2D3760 stashes `+4` into `+8`, clears attribute
    /// bits 0xDF (`SetCollisionAttribute(0xDF, 0)`, a mask and a value) and
    /// sets `+0x68` bit 2 when a parent exists and bit 2 is clear;
    /// otherwise Command_27 USA2D33C0..2D3454 restores `+8` into `+4` and
    /// clears bit 2 once no parent is left and bit 2 is set.
    ParentCollisionOverride {
        actor: ActorRef,
        attached: bool,
    },

    MovePointBuffer {
        actor: ActorRef,
        request: PointBufferRequest,
    },

    MovePause {
        actor: ActorRef,
        mode: i32,
    },

    MoveControl {
        actor: ActorRef,
        request: MoveControlRequest,
    },

    MoveVibration {
        actor: ActorRef,
        params: VibrationParams,
    },

    /// One ordered call owns the retained controller and any conditional
    /// A0 flag220/plugin tail. Typed requests are provenance, not a second run.
    FallControl {
        actor: ActorRef,
        request: FallControl,
    },

    /// Ordered Command2A/mode4 capture and connection mutation.
    MoveConnect {
        request: MoveConnect,
    },

    MoveThrow {
        actor: ActorRef,
        lanes: [f32; 4],
    },

    MoveStraight {
        actor: ActorRef,
        params: StraightParams,
    },

    MoveThrowToPoint {
        actor: ActorRef,

        flags: u32,
        /// Word 1.
        speed: f32,
        /// Word 2.
        rise: f32,

        point: [f32; 3],
    },

    CatchCameraPosition {
        actor: ActorRef,
        lanes: [f32; 4],
    },

    SetCharaPosition {
        actor: ActorRef,
        request: PositionRequest,
    },

    MovePosition {
        actor: ActorRef,
        request: PositionRequest,

        flags: u16,
        /// Encoded rate/span, `control & 0xFFFF`: units per frame while
        /// control bit 18 is clear, frames while it is set.
        duration: u16,

        speed_is_distance_rate: bool,
    },

    SetPersistenceAll {
        actor: ActorRef,
        value: bool,
    },

    SetPersistenceWithChild {
        actor: ActorRef,
        value: bool,
        name: NodeName,
    },

    Rotate {
        actor: ActorRef,
        request: RotateRequest,
    },

    /// CCharacterRotate::SetSpeedLimit 29DCB0 `(speed, frames)`. Command_2d
    /// 2D1F08 calls it last, after SetMovePosture (which clears +0x0C), so
    /// a timed posture move still turns at the limited speed.
    RotateSpeedLimit {
        actor: ActorRef,
        speed: f32,
        frames: f32,
    },

    RotatePostProcess {
        actor: ActorRef,
        request: RotatePostProcess,
    },

    SetNodePosture {
        actor: ActorRef,
    },

    HeadLook {
        actor: ActorRef,
        command: HeadLookCommand,
    },

    CaptureInitialize {
        target: Target,
        reset_rotation: bool,
    },

    SetEyeBallNumber {
        actor: ActorRef,
        number: u8,
    },

    SetEyeMoveType {
        actor: ActorRef,
        kind: u8,
    },

    SetEyeMoveManual {
        actor: ActorRef,
        direction: [f32; 2],
        speed: f32,
    },

    BlinkControl {
        actor: ActorRef,
        mode: u8,
        duration: f32,
    },

    MouthControl {
        actor: ActorRef,
        kind: u8,
        first: u8,
        second: u8,
    },

    QueryNode {
        actor: ActorRef,
        name: NodeName,
        query: NodeQuery,
        combine: QueryCombine,
        value_id: u16,
    },

    Particle {
        actor: ActorRef,
        name: NodeName,
        id: u16,
        position: PositionRequest,
    },

    EventLeaveEnterAll {},

    EventLeaveCharacter {
        character: (u32, u32),
        release: bool,
    },

    CharacterFlag {
        actor: ActorRef,
        bit: u8,
        set: bool,
    },

    StrongMotionBlend {
        actor: ActorRef,
        value: f32,
    },

    AttachLifeFlag {
        character: (u32, u32),
        group: u16,
    },

    CharaPutQuery {
        query: CharaPutQuery,
        group: u16,
        value_id: u16,
    },

    SetGroupLiveFlagNumber {
        group: u16,
        value_id: u16,
    },

    /// Command_a0's flag220 arms on the battle character's plugins (USA
    /// 2DA060, 2DA480, 2DA500), for a caller with no session interpreter.
    BattleMotion {
        actor: ActorRef,
        request: BattleMotion,
    },
}

/// What a Command_a0 battle arm asks of the subject's battle character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BattleMotion {
    /// Mode 11 without bit 26 (2DA110..2DA320): 0xFF detaches, any other
    /// value is the Param plugin's attack parameter id.
    AttackParameter { value: u8 },
    /// Mode 12 (2DA4E4..2DA4F4): Action::SetStsInvincible(arg >> 7 != 0).
    StatusInvincible { set: bool },
    /// Mode 13 (2DA564..2DA570): Action::MagicChargeCountDownStart().
    MagicCountdownStart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DataCentreKind {
    Modeling,

    Action,

    Animation,

    Algorithm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NodeQuery {
    DrawFlags,

    WorldPosition(u8),

    LocalPosition(u8),

    WorldEuler(u8),

    LocalEuler(u8),

    None,

    AnimationSignal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum QueryCombine {
    /// 0: store the query result as it is.
    Replace,
    /// 1: `result + value`.
    Add,
    /// 2: `value - result`.
    ReverseSubtract,

    /// 3: `value * result`.
    Multiply,
    /// 4: `value / result`, skipped when `result == 0`.
    Divide,
    /// 5: `value % result`, skipped when `result == 0`.
    Modulo,
    /// 6: `result & value`.
    And,
    /// 7: `result | value`.
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CharaPutQuery {
    Total,

    Live,

    DefaultLive,

    Zero,
}

/// One ordered thing a handler did.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Effect {
    Write(FieldWrite),
    Call(Call),
    Fail(EngineFail),
    /// An arm **inside** an otherwise transcribed handler that this port has
    /// not taken, reported in the position it would have run.
    ///
    /// The rule: a handler or sub-mode with nothing transcribed is
    /// `Err(Unimplemented)`; a handler whose dispatch, operands and requests
    /// *are* transcribed but whose tail is not keeps the transcription and
    /// carries the same typed value here, so a session never loses the part
    /// that is evidence and never silently runs the part that is not.
    Unimplemented(Unimplemented),
    /// The handler tests the preceding call's result and returns -1 without
    /// a `SetError` when it failed; nothing after this point runs.
    ReturnOnFailure,
}

/// What one actor command does to the world, in the handler's own order.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WorldMutation {
    /// The character the handler resolved, when it resolved one.
    pub target: Option<ActorRef>,
    pub effects: Vec<Effect>,
    /// Typed request provenance in handler order. Owned Fall and Connect requests
    /// have corresponding ordered calls; unowned callees instead
    /// retain their [`Effect::Unimplemented`] at the native call point.
    pub requests: Vec<ActorRequest>,
    /// Operand words the handler consumed, the character selector included.
    pub words_consumed: usize,
}

impl WorldMutation {
    fn new(target: Option<ActorRef>) -> Self {
        Self {
            target,
            effects: Vec::new(),
            requests: Vec::new(),
            words_consumed: 0,
        }
    }

    fn write(&mut self, target: Target, offset: u16, value: FieldValue) {
        self.effects.push(Effect::Write(FieldWrite {
            target,
            offset,
            value,
        }));
    }

    fn call(&mut self, call: Call) {
        self.effects.push(Effect::Call(call));
    }

    /// [`Effect::ReturnOnFailure`] after the call just pushed.
    fn return_on_failure(&mut self) {
        self.effects.push(Effect::ReturnOnFailure);
    }

    fn fall_call(&mut self, actor: ActorRef, request: FallControl) {
        self.requests
            .push(ActorRequest::FallControl { actor, request });
        self.call(Call::FallControl { actor, request });
    }

    fn connect_call(&mut self, request: MoveConnect) {
        self.requests
            .push(ActorRequest::MoveConnect(request.clone()));
        self.call(Call::MoveConnect { request });
    }

    fn fail(mut self, line: u32, code: u32) -> Self {
        self.effects.push(Effect::Fail(EngineFail { line, code }));
        self
    }

    /// The calls this mutation makes, for a test or a report.
    pub fn calls(&self) -> impl Iterator<Item = &Call> {
        self.effects.iter().filter_map(|effect| match effect {
            Effect::Call(call) => Some(call),
            _ => None,
        })
    }

    /// The field writes this mutation makes, in order.
    pub fn writes(&self) -> impl Iterator<Item = FieldWrite> + '_ {
        self.effects.iter().filter_map(|effect| match effect {
            Effect::Write(write) => Some(*write),
            _ => None,
        })
    }

    /// The untranscribed arms this mutation reports in place.
    pub fn unimplemented(&self) -> impl Iterator<Item = Unimplemented> + '_ {
        self.effects.iter().filter_map(|effect| match effect {
            Effect::Unimplemented(value) => Some(*value),
            _ => None,
        })
    }

    /// Push one [`ActorRequest`] and, in the same position of
    /// [`Self::effects`], the [`Unimplemented`] that names the callee this
    /// port does not own.
    fn request(&mut self, request: ActorRequest, opcode: u8, mode: SubMode) {
        self.requests.push(request);
        self.effects
            .push(Effect::Unimplemented(Unimplemented { opcode, mode }));
    }

    /// The typed records this mutation carries, in order.
    pub fn requests(&self) -> impl Iterator<Item = &ActorRequest> {
        self.requests.iter()
    }

    /// The `SetError` the handler raised, when it raised one.
    pub fn failure(&self) -> Option<EngineFail> {
        self.effects.iter().find_map(|effect| match effect {
            Effect::Fail(fail) => Some(*fail),
            _ => None,
        })
    }
}

// ---------------------------------------------------------------------------
// 3. Shared decoding
// ---------------------------------------------------------------------------

fn node_name(args: &DecodedArgs<'_>, selector: u8, cursor: usize) -> io::Result<(NodeName, usize)> {
    match selector & 3 {
        1 => {
            let mut name = [0u8; 16];
            for word in 0..4 {
                let value = args.word(cursor + word)?;
                name[word * 4..word * 4 + 4].copy_from_slice(&value.to_le_bytes());
            }
            Ok((NodeName::Inline(name), cursor + 4))
        }
        2 => Ok((
            args.object_name.map_or(NodeName::None, NodeName::Default),
            cursor,
        )),
        _ => Ok((NodeName::None, cursor)),
    }
}

/// Three consecutive `f32` operand words.
fn vector(args: &DecodedArgs<'_>, cursor: usize) -> io::Result<Vector3> {
    Ok(Vector3::new(
        f32::from_bits(args.word(cursor)?),
        f32::from_bits(args.word(cursor + 1)?),
        f32::from_bits(args.word(cursor + 2)?),
    ))
}

pub fn position_code(
    args: &DecodedArgs<'_>,
    code: u8,
    name_selector: u8,
    offset_mode: u8,
    ground_snap: bool,
    cursor: usize,
) -> io::Result<PositionRequest> {
    let source = PositionSource::from_selector(code);
    let mut at = cursor;
    let mut character = None;
    let mut stand = None;
    let mut inline = None;
    let mut name = NodeName::None;
    match code {
        0 | 1 => {
            if code == 1 {
                let word = args.word(at)?;
                character = Some((word & 0xFFFF, (word >> 16) & 0xFF));
                at += 1;
            } else {
                character = Some((
                    u32::from(args.default_character),
                    u32::from(args.default_variant),
                ));
            }
            let (resolved, next) = node_name(args, name_selector, at)?;
            name = resolved;
            at = next;
        }
        2 => {
            let (resolved, next) = node_name(args, name_selector, at)?;
            name = resolved;
            at = next;
        }
        3 => {
            stand = Some(args.word(at)?);
            at += 1;
        }
        4 => {
            inline = Some(vector(args, at)?);
            at += 3;
        }
        _ => {}
    }
    let offset = if offset_mode != 0 {
        let value = vector(args, at)?;
        at += 3;
        Some(value)
    } else {
        None
    };
    Ok(PositionRequest {
        source,
        name,
        character,
        stand,
        inline,
        offset,
        offset_mode,
        ground_snap,
        words: at - cursor,
    })
}

/// Resolve the leading character selector and find it in the live array.
fn resolve_target(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> io::Result<(Option<ActorRef>, usize)> {
    let (number, variant) = args.character_id()?;
    let (number, variant) = view.resolve(number, variant)?;
    Ok((view.find(number, variant), args.first_word()))
}

/// The standard "character not live" failure: `SetError(line, …, 0x8000)`,
/// `RadiCheckError(0x2718, 4)`, `return -1`.
const CHARACTER_ERROR: u32 = 10008;

// ---------------------------------------------------------------------------
// 4. Handlers
// ---------------------------------------------------------------------------

pub fn command_20(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    command_20_inner(args, view).map_err(|_| Unimplemented {
        opcode: 0x20,
        mode: SubMode::Whole,
    })
}

fn command_20_inner(args: &DecodedArgs<'_>, view: &WorldView<'_>) -> io::Result<WorldMutation> {
    let (raw_number, raw_variant) = args.character_id()?;
    let (number, variant) = view.resolve(raw_number, raw_variant)?;
    let mut cursor = args.first_word();
    let flags = args.word(cursor)?;
    cursor += 1;
    let path = args.argument >> 6;
    let mut mutation = WorldMutation::new(None);

    if path == 2 {
        for (bit, kind) in [
            (0u32, DataCentreKind::Modeling),
            (1, DataCentreKind::Action),
        ] {
            if flags & (1 << bit) == 0 {
                continue;
            }
            let word = args.word(cursor)?;
            cursor += 1;
            let (id, second) = if bit == 0 {
                (word & 0xFF, ((word >> 8) & 0xFF) as u8)
            } else {
                (word & 0xFFFF, 0)
            };
            mutation.call(Call::DataCentre {
                kind,
                character: number,
                id,
                second,
                priority: data_centre_priority(word),
            });
        }
        for slot in 0..8u32 {
            if flags & (1 << (slot + 2)) == 0 {
                continue;
            }
            let word = args.word(cursor)?;
            cursor += 1;
            mutation.call(Call::DataCentre {
                kind: DataCentreKind::Animation,
                character: number,
                id: word & 0xFFFF,
                second: 0,
                priority: data_centre_priority(word),
            });
        }
        if flags & 0x400 != 0 {
            let word = args.word(cursor)?;
            cursor += 1;
            mutation.call(Call::DataCentre {
                kind: DataCentreKind::Algorithm,
                character: number,
                id: word & 0xFFFF,
                second: 0,
                priority: data_centre_priority(word),
            });
        }
        mutation.words_consumed = cursor;
        return Ok(mutation);
    }

    let existing = view.find(number, variant);
    let mut actor = existing;
    // `[sp+0x88]`: the resolved variant, replaced by the one created.
    let mut slot_variant = variant;
    if existing.is_none() || path != 0 {
        let create_variant = if raw_variant >= 200 { 10 } else { variant };
        // USA2D4188..2D4190: GetEmptyCharaID picks the first free variant
        // from there; the create, event value 17 and the slot byte all use it.
        let create_variant = view.empty_variant(number, create_variant);
        slot_variant = create_variant;
        mutation.call(Call::CreateCharacter {
            number,
            variant: create_variant,
            mask: 0xFF,
        });
        // USA2D41AC..2D41B8: a null CreateCharacter returns -1 at once.
        mutation.return_on_failure();
        let created = ActorRef {
            index: existing.map_or(u16::MAX, |actor| actor.index),
            number,
            variant: create_variant,
        };
        actor = Some(created);
        mutation.call(Call::SetEventValue {
            id: 17,
            value: ((create_variant << 16) | number) as i32,
        });
        if raw_variant >= 200 {
            let index = raw_variant - 199;
            if index < 41 {
                mutation.write(
                    Target::ScriptSlot,
                    u16::try_from(0x34 + (40 - index)).unwrap_or(0x34),
                    FieldValue::U8((create_variant & 0xFF) as u8),
                );
            }
        }
    }
    let Some(actor) = actor else {
        mutation.words_consumed = cursor;
        return Ok(mutation);
    };
    mutation.target = Some(actor);

    if flags & 1 != 0 {
        let word = args.word(cursor)?;
        cursor += 1;
        let low = (word & 0xFF) as u8;
        let modelling = if low == 0xFF {
            ModellingSelector::FromPersonalData(view.armour_type)
        } else {
            ModellingSelector::Literal(low)
        };
        mutation.call(Call::LoadModelingData {
            actor,
            modelling,
            second: ((word >> 8) & 0xFF) as u8,

            attach: false,
        });
        // USA2D42E0: a failed modelling load returns -1.
        mutation.return_on_failure();
        // USA2D42F0..2D4320: the current character's reload sets only
        // Radi+0x175 bit 0 (DEBUG also clears bit 1; USA leaves it).
        if number == u32::from(view.current_character) {
            mutation.write(
                Target::UserConfig,
                0x175,
                FieldValue::Bit { bit: 0, set: true },
            );
        }
    }
    if flags & 2 != 0 {
        let word = args.word(cursor)?;
        cursor += 1;

        // USA2D4334..2D4418: the schedule-owned person refusal returns -1
        // with no SetError, before the action and every animation load.
        if view.person_schedule_owns_action(number, slot_variant) {
            mutation.words_consumed = cursor;
            return Ok(mutation);
        }
        mutation.call(Call::LoadActionData {
            actor,
            action: (word & 0xFFFF) as u16,
        });
        // USA2D440C: a failed action load returns -1.
        mutation.return_on_failure();
    }
    for slot in 0..8u32 {
        if flags & (1 << (slot + 2)) == 0 {
            continue;
        }
        let word = args.word(cursor)?;
        cursor += 1;
        mutation.call(Call::LoadAnimationData {
            actor,
            slot: slot as u8,
            set: (word & 0xFFFF) as u16,
        });
        // USA2D4458: a failed animation load returns -1.
        mutation.return_on_failure();
    }
    mutation.words_consumed = cursor;
    Ok(mutation)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeroState {
    pub live: Option<ActorRef>,

    pub handler: bool,

    pub reload_model: bool,
    /// `[[chara+0x74] + 0x18] >> 10`, the packed kind of animation slot 0.
    pub slot_zero_kind: Option<u32>,
}

pub const HERO_FIELD_ANIMATION_KIND: u16 = 0x0400;

pub fn hero_loading(state: HeroState, number: u32, selector: u8) -> WorldMutation {
    let mut mutation = WorldMutation::new(state.live);
    let actor = match state.live {
        None => {
            mutation.call(Call::CreateCharacter {
                number,
                variant: 0,
                mask: 0xFF,
            });
            let created = ActorRef {
                index: u16::MAX,
                number,
                variant: 0,
            };
            mutation.target = Some(created);
            mutation.call(Call::LoadModelingData {
                actor: created,
                modelling: ModellingSelector::Literal(selector),

                second: 1,

                attach: false,
            });
            created
        }
        // step1_01 382FD4..383038: Radi+0x175 bit 0 reloads a handled hero
        // through DetachData_Main(0x20D) and LoadModelingData; a hero with no
        // handler takes neither this nor the animation arm.
        Some(actor) if state.reload_model => {
            if state.handler {
                mutation.call(Call::DetachData { actor, mode: 0x20D });
                mutation.call(Call::LoadModelingData {
                    actor,
                    modelling: ModellingSelector::Literal(selector),
                    second: 1,
                    attach: false,
                });
            }
            actor
        }
        Some(actor) => {
            if state.slot_zero_kind != Some(1) {
                mutation.call(Call::LoadAnimationData {
                    actor,
                    slot: 0,
                    set: HERO_FIELD_ANIMATION_KIND | u16::from(selector),
                });
            }
            actor
        }
    };
    // Pass 1.
    mutation.call(Call::AttachData {
        actor,

        no_render: true,
    });
    mutation.write(
        Target::Character(actor),
        0x0A,
        FieldValue::Bit { bit: 1, set: true },
    );
    mutation.write(
        Target::Character(actor),
        0x0A,
        FieldValue::Bit { bit: 2, set: true },
    );
    mutation
}

fn data_centre_priority(word: u32) -> DataCentrePriority {
    let high = ((word >> 16) as u16) as i16;
    if high == i16::MIN {
        DataCentrePriority::LoadLowest
    } else if high > 0 {
        DataCentrePriority::Load(i32::from(high))
    } else if high == 0 {
        DataCentrePriority::Release(0x8000_0000)
    } else {
        DataCentrePriority::Release(high.unsigned_abs().into())
    }
}

pub fn command_21(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x21,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let word = args.word(cursor).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    mutation.words_consumed = cursor + 1;
    if let Some(actor) = target {
        if word & 1 != 0 {
            mutation.call(Call::DeleteCharacter {
                actor,
                flags: u32::from(args.argument >> 7),
            });
        } else {
            mutation.call(Call::DetachData {
                actor,
                mode: word >> 1,
            });
        }
    }
    Ok(mutation)
}

pub fn command_22(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x22,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    mutation.words_consumed = cursor;
    let Some(actor) = target else {
        return Ok(mutation.fail(295, CHARACTER_ERROR));
    };
    let no_render = args.argument >> 7 != 0;
    let with_child = (args.argument >> 6) & 1 != 0;
    let attached = view.actor(actor).is_some_and(|actor| actor.handler);
    if !attached {
        mutation.call(Call::AttachData { actor, no_render });
        // USA2D3E84..2D3E90: a failed AttachData returns -1 before
        // InhibitionCharacter and every flag write.
        mutation.return_on_failure();
    } else if with_child {
        mutation.call(Call::SetNoRenderFlagWithChild {
            actor,
            value: no_render,
        });
    } else {
        mutation.write(
            Target::Character(actor),
            0x0A,
            FieldValue::Bit {
                bit: 0,
                set: no_render,
            },
        );
        mutation.call(Call::SetNoRenderFlag {
            actor,
            value: no_render,
        });
    }
    mutation.call(Call::InhibitionCharacter { actor });
    if view.actor(actor).is_some_and(|actor| actor.display_record) {
        mutation.write(
            Target::DisplayRecord(actor),
            0x0A,
            FieldValue::Bit {
                bit: 0,
                set: (args.argument >> 1) & 1 != 0,
            },
        );
    }
    mutation.write(
        Target::Character(actor),
        0x0A,
        FieldValue::Bit {
            bit: 1,
            set: (args.argument >> 2) & 1 == 0,
        },
    );
    mutation.write(
        Target::Character(actor),
        0x0A,
        FieldValue::Bit { bit: 2, set: true },
    );
    Ok(mutation)
}

pub fn command_23(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x23,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(345, CHARACTER_ERROR));
    };
    if !view.actor(actor).is_some_and(|actor| actor.anim) {
        mutation.words_consumed = cursor;
        return Ok(mutation);
    }
    let behaviour_word = args.word(cursor).map_err(|_| unimplemented)?;
    let animation_word = args.word(cursor + 1).map_err(|_| unimplemented)?;
    let mut at = cursor + 2;
    let take = |bit: u8, at: &mut usize| -> Option<f32> {
        if args.argument & bit == 0 {
            return None;
        }
        let value = args.operands.get(*at).copied().map(f32::from_bits);
        *at += 1;
        value
    };
    let optional_float0 = take(0x02, &mut at);
    let optional_float1 = take(0x04, &mut at);
    let optional_float2 = take(0x08, &mut at);
    let play_speed = take(0x10, &mut at);
    let extra = if args.argument & 0x20 != 0 {
        let value = args.operands.get(at).copied().map(|word| word as i32);
        at += 1;
        value
    } else {
        None
    };
    let decoded = Command23 {
        animation_word,
        behaviour_word,
        optional_float0,
        optional_float1,
        optional_float2,
        play_speed,
        extra,
    };
    mutation.words_consumed = at;
    let (blend, start, end, speed) = decoded.floats();
    // USA2D3C0C..2D3C10: selector 0 always takes the Ez arm; argument
    // bits 6-7 are read only for a nonzero selector (2D3C70).
    if decoded.is_direct() && args.argument >> 6 != 0 {
        let selector = (animation_word >> 24) as u8;
        mutation.call(Call::SubAnimation {
            actor,
            request: SubAnimationRequest {
                index: animation_word & 0x00FF_FFFF,
                slot: selector.saturating_sub(1),
                behaviour: (behaviour_word & 0xFFFF) as u16,
                repeats: extra.unwrap_or(0),
                start_frame: start,
                end_frame: end,
                play_speed: speed,
                blend,
            },
        });
        return Ok(mutation);
    }
    let request = decoded.request();
    let copies = if matches!(request, SwitchRequest::Direct(_)) {
        let sub = (behaviour_word >> 16) & 0xFF;
        mutation.call(Call::ClearEzMotion { actor });
        AnimDatCopies {
            object_name: sub & 2 != 0 && args.object_name.is_some(),
            event_floats: sub & 4 != 0,
            slot_quads: sub & 8 != 0,
        }
    } else {
        AnimDatCopies::default()
    };
    mutation.call(Call::Animation {
        actor,
        request,
        copies,
    });
    Ok(mutation)
}

pub fn command_24(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x24,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(454, CHARACTER_ERROR));
    };
    if !view.actor(actor).is_some_and(|actor| actor.anim) {
        mutation.words_consumed = cursor;
        return Ok(mutation);
    }
    let word = args.word(cursor).map_err(|_| unimplemented)?;
    let high = args.argument >> 6;
    let mut at = cursor + 1;
    match word & 3 {
        1 => {
            let value = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
            at += 1;
            if high == 0 {
                mutation.call(Call::PlaySpeed {
                    actor,
                    speed: value,
                });
            } else {
                mutation.write(Target::Anim(actor), 0x324, FieldValue::F32(value));
            }
        }
        2 => {
            let value = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
            at += 1;
            if view
                .actor(actor)
                .is_some_and(|actor| actor.animation_speed_record)
            {
                mutation.write(
                    Target::AnimSpeedDiffer(actor),
                    0x20,
                    FieldValue::F32(value.abs()),
                );
            }
        }
        _ => {}
    }
    if word & 4 != 0 && high == 0 {
        let value = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
        at += 1;
        mutation.call(Call::AnimationFrame {
            actor,
            frame: value,
        });
    }
    mutation.call(Call::AnimationDiffer {
        actor,
        position: ((word >> 3) & 3) as u8,
        rotation: ((word >> 5) & 3) as u8,
    });
    mutation.words_consumed = at;
    Ok(mutation)
}

pub fn command_25(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x25,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    mutation.words_consumed = cursor;
    let Some(actor) = target else {
        return Ok(mutation.fail(530, CHARACTER_ERROR));
    };
    if !view.actor(actor).is_some_and(|actor| actor.anim) {
        return Ok(mutation);
    }
    let sub = args.argument >> 6 != 0;
    mutation.call(Call::StopAnimation { actor, sub });
    Ok(mutation)
}

pub fn command_26(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x26,
        mode: SubMode::Whole,
    };
    let (target, mut cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(child) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(563, CHARACTER_ERROR));
    };
    let background = args.argument & 0x10 != 0;
    let mut parent = None;
    if !background {
        let ((number, variant), next) = args
            .second_character_id(cursor, 2)
            .map_err(|_| unimplemented)?;
        cursor = next;
        let (number, variant) = view.resolve(number, variant).map_err(|_| unimplemented)?;
        parent = view.find(number, variant);
        if parent.is_none_or(|parent| parent.index == child.index) {
            mutation.words_consumed = cursor;
            return Ok(mutation.fail(582, CHARACTER_ERROR));
        }
    }
    let (name, next) =
        node_name(args, (args.argument >> 2) & 3, cursor).map_err(|_| unimplemented)?;
    cursor = next;
    mutation.words_consumed = cursor;

    // USA2D35E8..2D3660: the collision record `[mgr+0x44]+0x1C0+idx*4`; an
    // override an earlier attach left is restored before this one.
    let record = view.actor(child).is_some_and(|actor| actor.collision_class);
    if record
        && view
            .actor(child)
            .is_some_and(|actor| actor.collision_override)
    {
        mutation.write(Target::Collision(child), 0x04, FieldValue::U32(0));
        mutation.write(
            Target::Collision(child),
            0x68,
            FieldValue::Bit { bit: 2, set: false },
        );
    }
    match parent {
        Some(parent) => mutation.call(Call::AttachParent {
            child,
            parent,
            name,
            flags: args.argument >> 5,
        }),
        None => {
            // With no scene the node is null and CBackGround::AttachParent
            // returns -1 at once (273988..2739C4), so the call is a no-op.
            if view.background.kind != 0x2000 && view.background.scene {
                mutation.call(Call::AttachBackgroundParent {
                    child,
                    name,
                    flags: (args.argument >> 5) & 1,
                });
            }
        }
    }
    // USA2D3708..2D3760: any attach that leaves a hierarchy parent, bone or
    // background, first or repeated, gets the 0xDF collision override.
    if record {
        mutation.call(Call::ParentCollisionOverride {
            actor: child,
            attached: true,
        });
    }
    Ok(mutation)
}

pub fn command_27(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x27,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    mutation.words_consumed = cursor;
    let Some(actor) = target else {
        return Ok(mutation);
    };
    let Some(view_actor) = view.actor(actor) else {
        return Ok(mutation);
    };
    // USA2D336C..2D33BC: the path follows chr+0x34, the parent character
    // pointer only a bone attach sets; a background parent takes the
    // CBackGround arm.
    if view_actor.parent_node {
        mutation.call(Call::DetachParent {
            actor,
            flags: u32::from((args.argument >> 4) & 1) | (u32::from(args.argument >> 6) << 1),
        });
    } else {
        mutation.call(Call::DetachBackgroundParent {
            actor,
            flags: u32::from((args.argument >> 4) & 1),
        });
    }
    // USA2D3378, 2D33C0..2D3454: an actor that had any hierarchy parent and
    // has none after the detach gets its stashed collision attribute back.
    if view_actor.parent && view_actor.collision_class {
        mutation.call(Call::ParentCollisionOverride {
            actor,
            attached: false,
        });
    }
    Ok(mutation)
}

pub fn command_28(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x28,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    mutation.words_consumed = args.operands.len();
    let Some(actor) = target else {
        return Ok(mutation.fail(685, CHARACTER_ERROR));
    };
    if !view.actor(actor).is_some_and(|actor| actor.move_class) {
        return Ok(mutation);
    }
    // USA 2D31BC: fewer than three words size AllocBuffer(0), which returns
    // -1 before Clear (29BA50); no point follows, so nothing changes.
    if args.operand_count < 3 {
        return Ok(mutation);
    }
    let Some(rest) = args.operands.get(cursor..) else {
        return Err(unimplemented);
    };
    let request =
        decode_point_buffer(args.argument, args.operand_count, rest).map_err(|_| unimplemented)?;
    mutation.call(Call::MovePointBuffer { actor, request });
    Ok(mutation)
}

pub fn command_29(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x29,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    mutation.words_consumed = cursor;
    let Some(actor) = target else {
        return Ok(mutation.fail(742, CHARACTER_ERROR));
    };
    if view.actor(actor).is_some_and(|actor| actor.move_class) {
        mutation.call(Call::MovePause {
            actor,
            mode: decode_move_pause(args.argument),
        });
    }
    Ok(mutation)
}

pub fn command_2a(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let mode = (args.argument >> 4) & 0xF;
    let unimplemented = || Unimplemented {
        opcode: 0x2a,
        mode: SubMode::Argument {
            shift: 4,
            mask: 0xF,
            value: mode,
        },
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented())?;
    let mut mutation = WorldMutation::new(target);
    mutation.words_consumed = cursor;
    let Some(actor) = target else {
        return Ok(mutation.fail(789, CHARACTER_ERROR));
    };
    if !view.actor(actor).is_some_and(|actor| actor.move_class) {
        return Ok(mutation);
    }
    if mode >= 9 {
        return Ok(mutation);
    }
    match mode {
        0 => {
            let Some(rest) = args.operands.get(cursor..) else {
                return Err(unimplemented());
            };
            let request = decode_move_control(args.argument, rest).map_err(|_| unimplemented())?;
            mutation.words_consumed = cursor + 1;
            mutation.call(Call::MoveControl { actor, request });
            mutation.call(Call::InhibitionCharacter { actor });
            Ok(mutation)
        }
        // The table's entry for mode 1 is the handler's own `return 0`.
        1 => Ok(mutation),
        2 => command_2a_vibration(args, actor, mutation, cursor).map_err(|_| unimplemented()),
        3 => command_2a_throw(args, actor, mutation, cursor).map_err(|_| unimplemented()),
        4 => command_2a_connect(args, view, actor, mutation, cursor, mode)
            .map_err(|_| unimplemented()),
        5 => command_2a_straight(args, actor, mutation, cursor).map_err(|_| unimplemented()),
        6 => command_2a_throw_to_point(args, actor, mutation, cursor).map_err(|_| unimplemented()),
        7 => command_2a_fall(args, actor, mutation, cursor).map_err(|_| unimplemented()),
        8 => {
            let lanes = [
                f32::from_bits(args.word(cursor).map_err(|_| unimplemented())?),
                f32::from_bits(args.word(cursor + 1).map_err(|_| unimplemented())?),
                f32::from_bits(args.word(cursor + 2).map_err(|_| unimplemented())?),
                f32::from_bits(args.word(cursor + 3).map_err(|_| unimplemented())?),
            ];
            mutation.words_consumed = cursor + 4;
            mutation.call(Call::CatchCameraPosition { actor, lanes });
            Ok(mutation)
        }
        _ => Err(unimplemented()),
    }
}

fn command_2a_vibration(
    args: &DecodedArgs<'_>,
    actor: ActorRef,
    mut mutation: WorldMutation,
    cursor: usize,
) -> io::Result<WorldMutation> {
    let attribute = args.word(cursor)?;
    let raw = args.word(cursor + 1)?;
    let count = if (attribute >> 8) & 3 != 0 {
        raw
    } else {
        float_to_u32(f32::from_bits(raw))
    };
    let mut lanes = [0.0f32; 6];
    for (index, lane) in lanes.iter_mut().enumerate() {
        *lane = f32::from_bits(args.word(cursor + 2 + index)?);
    }
    mutation.words_consumed = cursor + 8;
    mutation.call(Call::MoveVibration {
        actor,
        params: vibration_set_param(attribute, count, lanes),
    });
    Ok(mutation)
}

fn command_2a_throw(
    args: &DecodedArgs<'_>,
    actor: ActorRef,
    mut mutation: WorldMutation,
    cursor: usize,
) -> io::Result<WorldMutation> {
    let mut lanes = [0.0f32; 4];
    for (index, lane) in lanes.iter_mut().enumerate() {
        *lane = f32::from_bits(args.word(cursor + index)?);
    }
    mutation.words_consumed = cursor + 4;
    mutation.call(Call::MoveThrow { actor, lanes });
    Ok(mutation)
}

fn command_2a_straight(
    args: &DecodedArgs<'_>,
    actor: ActorRef,
    mut mutation: WorldMutation,
    cursor: usize,
) -> io::Result<WorldMutation> {
    let flags = args.word(cursor)?;
    let mut at = cursor + 1;
    let quad = |at: &mut usize| -> io::Result<[f32; 4]> {
        let value = [
            f32::from_bits(args.word(*at)?),
            f32::from_bits(args.word(*at + 1)?),
            f32::from_bits(args.word(*at + 2)?),
            1.0,
        ];
        *at += 3;
        Ok(value)
    };
    let start = quad(&mut at)?;
    let second = if flags & 1 != 0 {
        Some(quad(&mut at)?)
    } else {
        None
    };
    let low = if flags & 2 != 0 {
        Some(quad(&mut at)?)
    } else {
        None
    };
    let high = if flags & 4 != 0 {
        Some(quad(&mut at)?)
    } else {
        None
    };
    let duration = if flags & 8 != 0 {
        let value = f32::from_bits(args.word(at)?);
        at += 1;
        value
    } else {
        -1.0
    };
    mutation.words_consumed = at;
    mutation.call(Call::MoveStraight {
        actor,
        params: straight_set_param(start, second, low, high, duration),
    });
    Ok(mutation)
}

fn command_2a_throw_to_point(
    args: &DecodedArgs<'_>,
    actor: ActorRef,
    mut mutation: WorldMutation,
    cursor: usize,
) -> io::Result<WorldMutation> {
    let flags = args.word(cursor)?;
    let speed = f32::from_bits(args.word(cursor + 1)?);
    let rise = f32::from_bits(args.word(cursor + 2)?);
    let point = [
        f32::from_bits(args.word(cursor + 4)?),
        f32::from_bits(args.word(cursor + 5)?),
        f32::from_bits(args.word(cursor + 6)?),
    ];
    mutation.words_consumed = cursor + 7;
    mutation.call(Call::MoveThrowToPoint {
        actor,
        flags,
        speed,
        rise,
        point,
    });
    Ok(mutation)
}

fn command_2a_fall(
    args: &DecodedArgs<'_>,
    actor: ActorRef,
    mut mutation: WorldMutation,
    cursor: usize,
) -> io::Result<WorldMutation> {
    let flags = args.word(cursor)?;
    let velocity = [
        f32::from_bits(args.word(cursor + 1)?),
        f32::from_bits(args.word(cursor + 2)?),
        f32::from_bits(args.word(cursor + 3)?),
    ];
    mutation.words_consumed = cursor + 4;
    mutation.fall_call(
        actor,
        FallControl::SetInertiaMove {
            velocity,
            flag: flags & 2 != 0,
        },
    );
    if flags & 4 != 0 {
        mutation.fall_call(actor, FallControl::FallStartDefault);
    }
    Ok(mutation)
}

#[allow(clippy::too_many_lines)]
fn command_2a_connect(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
    actor: ActorRef,
    mut mutation: WorldMutation,
    cursor: usize,
    _mode: u8,
) -> io::Result<WorldMutation> {
    let word0 = args.word(cursor)?;
    let connect_type = (word0 & 0xFF) as u8;
    let control = (word0 >> 16) as u16;
    let mut at = cursor + 1;
    if connect_type == 0 {
        mutation.words_consumed = at;
        mutation.connect_call(MoveConnect {
            actor,
            connect_type: 0,
            control,
            target: None,
            name: None,
            capture_offset: None,
            reset: false,
            params: ConnectParams::init(),
            written: ConnectWrites::default(),
            rotate: ConnectRotate::None,
        });
        return Ok(mutation);
    }
    let target = if connect_type == 0xFF {
        None
    } else {
        match control & 3 {
            selector @ (0 | 1) => {
                let (number, variant) = if selector == 0 {
                    (
                        u32::from(args.default_character),
                        u32::from(args.default_variant),
                    )
                } else {
                    let word = args.word(at)?;
                    at += 1;
                    (word & 0xFFFF, (word >> 16) & 0xFF)
                };
                Some(ConnectTarget::Character {
                    character: view.resolve(number, variant)?,
                })
            }
            2 => Some(ConnectTarget::Map),
            _ => Some(ConnectTarget::Camera),
        }
    };
    let name = if (control >> 2) & 3 == 0 {
        None
    } else {
        let (name, next) = node_name(args, ((control >> 2) & 3) as u8, at)?;
        at = next;
        Some(name)
    };
    let capture_offset = if control & 0x10 != 0 {
        let value = vector(args, at)?;
        at += 3;
        Some(value)
    } else {
        None
    };
    let mut params = ConnectParams::init();
    let mut written = ConnectWrites::default();
    let lane = |at: &mut usize, bit: u16| -> io::Result<Option<f32>> {
        if control & bit == 0 {
            return Ok(None);
        }
        let value = f32::from_bits(args.word(*at)?);
        *at += 1;
        Ok(Some(value))
    };

    if let Some(value) = lane(&mut at, 0x20)?
        && 0.0 <= value
    {
        params.angle_x = value;
        written.angle_x = true;
    }
    if let Some(value) = lane(&mut at, 0x40)?
        && 0.0 <= value
    {
        params.angle_y = value;
        written.angle_y = true;
    }
    if let Some(value) = lane(&mut at, 0x80)? {
        params.rate_b = value;
        params.limit_a = -1.0;
        written.rate_b = true;
        written.limit_a = true;
    }
    if let Some(value) = lane(&mut at, 0x400)? {
        params.limit_a = value;
        written.limit_a = true;
    }
    if let Some(value) = lane(&mut at, 0x100)? {
        params.speed_b = value;
        params.limit_b = -1.0;
        written.speed_b = true;
        written.limit_b = true;
    }
    if let Some(value) = lane(&mut at, 0x800)? {
        params.limit_b = value;
        written.limit_b = true;
    }
    if control & 0x200 != 0 {
        let value = vector(args, at)?;
        at += 3;
        params.offset = [value.x, value.y, value.z, 1.0];
        written.offset = true;
    }
    let rotate = match (control >> 12) & 3 {
        0 => ConnectRotate::None,
        2 => ConnectRotate::Target,
        _ => ConnectRotate::Stop,
    };

    let tail = (control >> 14) & 3;
    if tail != 0 {
        params.field_152 = u8::from(tail != 1);
        written.field_152 = true;
    }
    mutation.words_consumed = at;
    mutation.connect_call(MoveConnect {
        actor,
        connect_type,
        control,
        target,
        name,
        capture_offset,
        reset: target.is_some(),
        params,
        written,
        rotate,
    });
    Ok(mutation)
}

pub fn command_2b(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x2b,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(1152, CHARACTER_ERROR));
    };
    let word = args.word(cursor).map_err(|_| unimplemented)?;
    mutation.words_consumed = cursor + 1;
    if view.actor(actor).is_some_and(|actor| actor.anim) {
        mutation.call(Call::PrecreateAnimation {
            actor,
            count: (word & 0xFF) as u8,
            mode: args.argument >> 6,
        });
    }
    Ok(mutation)
}

pub fn command_2c(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x2c,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(1181, CHARACTER_ERROR));
    };
    let (name, next) =
        node_name(args, (args.argument >> 1) & 3, cursor).map_err(|_| unimplemented)?;
    mutation.words_consumed = next;
    let value = args.argument >> 7 != 0;
    if args.argument & 0x40 == 0 {
        if view.actor(actor).is_some_and(|actor| actor.handler) {
            mutation.call(Call::SetPersistenceAll { actor, value });
        }
    } else {
        mutation.call(Call::SetPersistenceWithChild { actor, value, name });
    }
    Ok(mutation)
}

pub fn command_2d(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let whole = Unimplemented {
        opcode: 0x2d,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| whole)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(1222, CHARACTER_ERROR));
    };
    let control = args.word(cursor).map_err(|_| whole)?;
    let mut at = cursor + 1;
    let frames = control >> 16;
    let option_arm = control & 0x200 != 0;

    if frames == 0 {
        mutation.words_consumed = at;
        if option_arm {
            mutation.call(Call::SetCharacterAttribute {
                actor,
                index: 3,
                value: 0,
            });
            if view.actor(actor).is_some_and(|actor| actor.option_class) {
                mutation.call(Call::CaptureInitialize {
                    target: Target::Option(actor),
                    reset_rotation: false,
                });
                for offset in [0x10u16, 0x14, 0x18, 0x1C] {
                    mutation.write(Target::Option(actor), offset, FieldValue::Zero);
                }
            }
        } else if view.actor(actor).is_some_and(|actor| actor.rotate_class) {
            mutation.call(Call::CaptureInitialize {
                target: Target::Rotate(actor),
                reset_rotation: true,
            });
            mutation.write(Target::Rotate(actor), 0x08, FieldValue::Zero);
            mutation.write(Target::Rotate(actor), 0x0C, FieldValue::Zero);
        }
        return Ok(mutation);
    }

    let duration = if frames == 0xFFFF {
        -1.0f32
    } else {
        frames as f32
    };
    // Control bits 6-8: one operand float per set bit, in lane order.
    let mut euler = [0.0f32; 3];
    let mut flags = 0u32;
    for (lane, value) in euler.iter_mut().enumerate() {
        if control & (1 << (lane + 6)) != 0 {
            *value = f32::from_bits(args.word(at).map_err(|_| whole)?);
            at += 1;
            flags |= 1 << lane;
        }
    }
    let speed_limit = if control & 0x1000 != 0 {
        let first = f32::from_bits(args.word(at).map_err(|_| whole)?);
        let second = f32::from_bits(args.word(at + 1).map_err(|_| whole)?);
        at += 2;
        Some((first, second))
    } else {
        None
    };
    flags |= ((control >> 13) & 1) << 5;
    let operation = (control & 0xF) as u8;
    let postprocess = ((control >> 4) & 3) as u8;

    if option_arm {
        return command_2d_option(args, view, actor, mutation, control, at, euler, duration);
    }

    if !view.actor(actor).is_some_and(|actor| actor.rotate_class) {
        mutation.words_consumed = at;
        return Ok(mutation);
    }
    mutation.write(Target::Rotate(actor), 0x40, FieldValue::F32(0.2));
    mutation.write(Target::Rotate(actor), 0x0C, FieldValue::Zero);
    let duration = if postprocess >= 2 { 1.0 } else { duration };
    mutation.call(Call::CaptureInitialize {
        target: Target::Rotate(actor),
        reset_rotation: false,
    });
    mutation.write(Target::Rotate(actor), 0x08, FieldValue::Zero);
    mutation.write(Target::Rotate(actor), 0x0C, FieldValue::Zero);

    let effective = if operation == 15 && control & 0x1C0 == 0 {
        16
    } else {
        operation
    };
    let (rotate_target, next) =
        command_2d_rotate_target(args, view, effective, control, at).map_err(|_| whole)?;
    at = next;
    if matches!(effective, 9 | 10 | 15) {
        flags |= 8;
    }
    if matches!(effective, 1 | 2 | 9 | 10) && control & 0x800 != 0 {
        flags |= 0x10;
    }
    mutation.words_consumed = at;
    if matches!(rotate_target, RotateTarget::Halt) {
        mutation.write(Target::Rotate(actor), 0x08, FieldValue::U32(3));
        mutation.write(Target::Rotate(actor), 0x0C, FieldValue::Zero);
    }
    mutation.call(Call::Rotate {
        actor,
        request: RotateRequest {
            target: rotate_target,
            operation: effective,
            postprocess,
            duration,
            flags,
            euler,
        },
    });
    if effective != 16 {
        let request = match postprocess {
            0 => RotatePostProcess::Product,
            1 => RotatePostProcess::None,
            other => {
                let flags = move_posture_flags(other, flags);
                RotatePostProcess::MovePosture {
                    flags,

                    frames: frames as f32,
                    controller: posture_controller(flags),
                    dead_to_euler: true,
                }
            }
        };
        if matches!(request, RotatePostProcess::Product) {
            mutation.write(Target::Rotate(actor), 0x30, FieldValue::CopyFrom(0x20));
        }
        mutation.call(Call::RotatePostProcess { actor, request });
        if matches!(request, RotatePostProcess::Product) {
            mutation.call(Call::SetNodePosture { actor });

            mutation.write(Target::Rotate(actor), 0x40, FieldValue::F32(1.0));
            mutation.write(Target::Rotate(actor), 0x0C, FieldValue::Zero);
        }
    }
    // 2D1F08: SetSpeedLimit follows every post-process.
    if let Some((speed, frames)) = speed_limit {
        mutation.call(Call::RotateSpeedLimit {
            actor,
            speed,
            frames,
        });
    }
    Ok(mutation)
}

fn command_2d_rotate_target(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
    operation: u8,
    control: u32,
    cursor: usize,
) -> io::Result<(RotateTarget, usize)> {
    let mut at = cursor;
    match operation {
        0 => {
            let value = vector(args, at)?;
            at += 3;
            Ok((RotateTarget::Vector(value), at))
        }
        1 | 2 | 9 | 10 => {
            let (name, next) = node_name(args, (args.argument >> 2) & 3, at)?;
            at = next;
            let offset = if control & 0x400 != 0 {
                let value = vector(args, at)?;
                at += 3;
                Some(value)
            } else {
                None
            };
            if operation == 1 || operation == 9 {
                let ((number, variant), next) = args.second_character_id_unmasked(at, 2)?;
                at = next;
                let character = view.resolve(number, variant)?;
                Ok((
                    RotateTarget::Character {
                        character,
                        name,
                        offset,
                    },
                    at,
                ))
            } else {
                Ok((RotateTarget::MapObject { name, offset }, at))
            }
        }
        3 | 11 => {
            let stand = args.word(at)? & 0xFFFF;
            at += 1;
            let offset = if control & 0x400 != 0 {
                let value = vector(args, at)?;
                at += 3;
                Some(value)
            } else {
                None
            };
            if operation == 3 {
                Ok((
                    RotateTarget::StandVector {
                        stand,
                        offset,
                        rotate_offset: control & 0x800 != 0,
                    },
                    at,
                ))
            } else {
                Ok((RotateTarget::StandPosture { stand }, at))
            }
        }
        6 => Ok((RotateTarget::Halt, at)),
        7 => {
            let (number, variant) = args.character_id()?;
            Ok((
                RotateTarget::CharacterDiffer {
                    character: view.resolve(number, variant)?,
                },
                at,
            ))
        }
        8 => {
            let mut lanes = [0.0f32; 3];
            for (lane, value) in lanes.iter_mut().enumerate() {
                if control & (1 << (lane + 6)) != 0 {
                    *value = f32::from_bits(args.word(at)?);
                    at += 1;
                }
            }
            Ok((RotateTarget::Posture(lanes), at))
        }
        15 => {
            let (number, variant) = args.character_id()?;
            Ok((
                RotateTarget::SelfCharacter {
                    character: view.resolve(number, variant)?,
                },
                at,
            ))
        }
        _ => Ok((RotateTarget::None, at)),
    }
}

/// The option capture's stored target name: `None` for the null pointer,
/// otherwise `strncpy(capture+0x90, name, 15)` over the zeroed field
/// (CCharacterCapture 291180 / 2910DC after Initialize 291A8C).
fn capture_name(name: NodeName) -> Option<[u8; 16]> {
    let (NodeName::Inline(bytes) | NodeName::Default(bytes)) = name else {
        return None;
    };
    let mut stored = [0u8; 16];
    for (out, byte) in stored
        .iter_mut()
        .zip(bytes.iter().take(15).take_while(|byte| **byte != 0))
    {
        *out = *byte;
    }
    Some(stored)
}

#[allow(clippy::too_many_arguments)]
fn command_2d_option(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
    actor: ActorRef,
    mut mutation: WorldMutation,
    control: u32,
    cursor: usize,
    euler: [f32; 3],
    duration: f32,
) -> Result<WorldMutation, Unimplemented> {
    let mode = (control & 0xF) as u8;
    let unimplemented = Unimplemented {
        opcode: 0x2d,
        mode: SubMode::Operand {
            word: cursor,
            shift: 0,
            mask: 0xF,
            value: u32::from(mode),
        },
    };
    // USA2D1F30..2D1F60 (DEBUG 2F06B0/2F06E0): a null Option class returns
    // 0 first; attribute 3 is set only once the class exists.
    if !view.actor(actor).is_some_and(|actor| actor.option_class) {
        mutation.words_consumed = cursor;
        return Ok(mutation);
    }
    mutation.call(Call::SetCharacterAttribute {
        actor,
        index: 3,
        value: 1,
    });
    let pitch_offset = (control & 0x40 != 0).then_some(euler[0]);
    let yaw_offset = (control & 0x80 != 0).then_some(euler[1]);
    if pitch_offset.is_some() {
        mutation.write(Target::Option(actor), 0x28, FieldValue::F32(euler[0]));
    }
    if yaw_offset.is_some() {
        mutation.write(Target::Option(actor), 0x2C, FieldValue::F32(euler[1]));
    }
    let postprocess = (control >> 4) & 3;
    let mut at = cursor;
    let request = match mode {
        0 => {
            let value = vector(args, at).map_err(|_| unimplemented)?;
            at += 3;
            HeadLookRequest::Capture {
                target: LookTarget::Vector([value.x, value.y, value.z]),
                postprocess,
                duration,
            }
        }
        1 | 2 => {
            let (name, next) =
                node_name(args, (args.argument >> 2) & 3, at).map_err(|_| unimplemented)?;
            at = next;

            let offset = crate::head_look::CaptureOffset {
                vector: if control & 0x400 != 0 {
                    let value = vector(args, at).map_err(|_| unimplemented)?;
                    at += 3;
                    [value.x, value.y, value.z]
                } else {
                    [0., 0., 0.]
                },
                // USA2D2108..2D211C, 2D21C4..2D21D8: the flag is bit 11 of the
                // saved argument byte ([sp+0xC8], 2D162C), so it is always 0.
                local: (u32::from(args.argument) >> 11) & 1 != 0,
            };
            let name = capture_name(name);
            let target = if mode == 1 {
                let ((number, variant), next) = args
                    .second_character_id_unmasked(at, 2)
                    .map_err(|_| unimplemented)?;
                at = next;
                let (number, variant) = view.resolve(number, variant).map_err(|_| unimplemented)?;
                // USA2D2100: the decoded node name reaches SetTargetCharacter.
                LookTarget::Character {
                    character: (number & 0xFFFF) as u16,
                    variant: (variant & 0xFFFF) as u16,
                    name,
                    offset,
                }
            } else {
                // USA2D21BC: SetTargetMapObject takes the same name.
                LookTarget::MapObject { name, offset }
            };
            HeadLookRequest::Capture {
                target,
                postprocess,
                duration,
            }
        }
        8 => {
            let mut angles = euler;
            for (lane, value) in angles.iter_mut().enumerate() {
                if control & (1 << (lane + 6)) != 0 {
                    let extra = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
                    at += 1;
                    *value += extra;
                }
            }
            HeadLookRequest::HeadAngle {
                pitch: angles[0],
                yaw: angles[1],
                flags: postprocess,
            }
        }
        15 => {
            mutation.call(Call::CaptureInitialize {
                target: Target::Option(actor),
                reset_rotation: false,
            });
            for offset in [0x10u16, 0x14, 0x18, 0x1C] {
                mutation.write(Target::Option(actor), offset, FieldValue::Zero);
            }
            HeadLookRequest::ClearCapture
        }
        _ => {
            mutation.words_consumed = at;
            return Ok(mutation);
        }
    };
    mutation.words_consumed = at;
    mutation.call(Call::HeadLook {
        actor,
        command: HeadLookCommand {
            pitch_offset,
            yaw_offset,
            request,
        },
    });
    Ok(mutation)
}

pub fn command_2e(
    _args: &DecodedArgs<'_>,
    _view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    Ok(WorldMutation::default())
}

pub fn command_2f(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x2f,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let first = args.word(cursor).map_err(|_| unimplemented)?;
    let second = args.word(cursor + 1).map_err(|_| unimplemented)?;
    mutation.words_consumed = cursor + 2;
    let Some(actor) = target else {
        return Ok(mutation.fail(1590, CHARACTER_ERROR));
    };
    mutation.call(Call::SetCharaCollisionAttribute {
        actor,
        mask: first,
        value: second,
    });
    mutation.call(Call::SetCharacterAttribute {
        actor,
        index: 2,
        value: i32::from((args.argument >> 1) & 1 == 0),
    });
    Ok(mutation)
}

pub fn command_30(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x30,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let control = args.word(cursor).map_err(|_| unimplemented)?;
    let Some(actor) = target else {
        mutation.words_consumed = cursor + 1;
        return Ok(mutation.fail(1617, CHARACTER_ERROR));
    };
    let code = (args.argument >> 5) & 7;
    let mut request = position_code(
        args,
        code,
        (args.argument >> 1) & 3,
        (args.argument >> 3) & 3,
        (control >> 16) & 1 != 0,
        cursor + 1,
    )
    .map_err(|_| unimplemented)?;

    request.character = request
        .character
        .map(|(number, variant)| view.resolve(number, variant))
        .transpose()
        .map_err(|_| unimplemented)?;
    mutation.words_consumed = cursor + 1 + request.words;
    let duration = (control & 0xFFFF) as u16;
    let has_move = view.actor(actor).is_some_and(|actor| actor.move_class);
    if duration == 0 || !has_move {
        mutation.call(Call::SetCharaPosition { actor, request });
        mutation.call(Call::InhibitionCharacter { actor });
    } else {
        mutation.call(Call::MovePosition {
            actor,
            request,
            flags: ((control >> 17) & 1) as u16,
            duration,
            speed_is_distance_rate: control & 0x0004_0000 == 0,
        });
    }
    Ok(mutation)
}

pub fn command_31(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x31,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(1676, CHARACTER_ERROR));
    };
    let flags = args.word(cursor).map_err(|_| unimplemented)?;
    let mut at = cursor + 1;
    let mut writes: Vec<AttributeWrite> = Vec::new();
    if flags & 0x1 != 0 {
        let count = (args.word(at).map_err(|_| unimplemented)? & 7) as u8;
        at += 1;
        writes.push(AttributeWrite {
            offset: 0x0A,
            value: AttributeValue::Field {
                shift: 1,
                mask: 7,
                value: count,
            },
            indirect: false,
        });
        for lane in 0..u16::from(count) {
            writes.push(AttributeWrite {
                offset: 0x64 + lane * 4,
                value: AttributeValue::F32(f32::from_bits(
                    args.word(at).map_err(|_| unimplemented)?,
                )),
                indirect: false,
            });
            at += 1;
        }
    }
    for (bit, offset) in [
        (0x2u32, 0x80u16),
        (0x4, 0x84),
        (0x8, 0x88),
        (0x10, 0x8C),
        (0x20, 0x0C),
        (0x40, 0x10),
    ] {
        if flags & bit != 0 {
            writes.push(AttributeWrite {
                offset,
                value: AttributeValue::F32(f32::from_bits(
                    args.word(at).map_err(|_| unimplemented)?,
                )),
                indirect: false,
            });
            at += 1;
        }
    }
    if flags & 0x80 != 0 {
        writes.push(AttributeWrite {
            offset: 0x14,
            value: AttributeValue::U16((args.word(at).map_err(|_| unimplemented)? & 0xFFFF) as u16),
            indirect: true,
        });
        at += 1;
    }
    if flags & 0x100 != 0 {
        at += 1;
    }
    if flags & 0x200 != 0 {
        let first = args.word(at).map_err(|_| unimplemented)?;
        let second = args.word(at + 1).map_err(|_| unimplemented)?;
        let third = args.word(at + 2).map_err(|_| unimplemented)?;
        at += 3;
        for (offset, value) in [
            (0x92u16, first >> 16),
            (0x94, second & 0xFFFF),
            (0x96, second >> 16),
            (0x98, third & 0xFFFF),
            (0x9A, third >> 16),
        ] {
            writes.push(AttributeWrite {
                offset,
                value: AttributeValue::U16((value & 0xFFFF) as u16),
                indirect: false,
            });
        }
    }
    match (flags >> 10) & 3 {
        1 => writes.push(AttributeWrite {
            offset: 0x0B,
            value: AttributeValue::Field {
                shift: 6,
                mask: 1,
                value: 0,
            },
            indirect: false,
        }),
        2 => writes.push(AttributeWrite {
            offset: 0x0B,
            value: AttributeValue::Field {
                shift: 6,
                mask: 1,
                value: 1,
            },
            indirect: false,
        }),
        _ => {}
    }
    let walk = if flags & 0x1000 != 0 {
        let first = args.word(at).map_err(|_| unimplemented)?;
        let second = args.word(at + 1).map_err(|_| unimplemented)?;
        at += 2;
        let radius = hundredths(second & 0xFFFF);

        view.actor(actor)
            .is_some_and(|actor| actor.collision_class)
            .then_some(WalkCollisionOverride {
                radius,
                // USA2D1238..2D1244: record +10 and +14, the half extents
                // SetupCollisionData copies from the volume (2A2298/2A22A0).
                half_x: hundredths(first & 0xFFFF),
                half_z: hundredths(first >> 16),
                resetup: radius == 0.0,
            })
    } else {
        None
    };
    mutation.words_consumed = at;
    let setup = AttributeSetup {
        actor,
        flags,
        through_clone_when_present: true,
        writes,
        walk,
    };
    // USA2D0EC8..2D1244: every flag form writes the RCAD and the walk record.
    mutation
        .requests
        .push(ActorRequest::AttributeSetup(setup.clone()));
    mutation.call(Call::AttributeSetup { request: setup });
    Ok(mutation)
}

fn hundredths(value: u32) -> f32 {
    value as f32 / 100.0
}

pub fn command_32(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    command_32_with_duration(args, view, None)
}

/// The World supplies an indirect duration read from the originating SCR_DATA.
/// Keeping that read outside the pure decoder preserves its shared RNG owner.
pub(crate) fn command_32_with_duration(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
    indirect_duration: Option<i32>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x32,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(1835, CHARACTER_ERROR));
    };
    let word0 = args.word(cursor).map_err(|_| unimplemented)?;
    let word1 = args.word(cursor + 1).map_err(|_| unimplemented)?;
    mutation.words_consumed = cursor + 2;
    // USA2D07FC..2D0814 reads the duration before the name and manager record.
    let duration = if args.argument & 0x10 != 0 {
        let Some(duration) = indirect_duration else {
            mutation.call(Call::GetEventValue { id: word1 & 0xFFFF });
            mutation.effects.push(Effect::Unimplemented(Unimplemented {
                opcode: 0x32,
                mode: SubMode::Argument {
                    shift: 4,
                    mask: 1,
                    value: 1,
                },
            }));
            return Ok(mutation);
        };
        duration
    } else {
        word1 as i32
    } as f32;
    let (name, mut at) =
        node_name(args, (args.argument >> 1) & 3, cursor + 2).map_err(|_| unimplemented)?;
    mutation.words_consumed = at;
    if !view
        .actor(actor)
        .is_some_and(|actor| actor.auto_rate_record)
    {
        return Ok(mutation);
    }
    let with_child = word0 & 0x2000_0000 != 0;
    let shared = (u32::from((args.argument >> 3) & 1) << 26)
        | (((word0 >> 30) & 1) << 25)
        | (((word0 >> 31) & 1) << 16)
        | (((word0 >> 31) & 1) << 7)
        | (((word0 >> 28) & 1) << 6);
    let mut actions: Vec<AutoRateAction> = Vec::new();
    if duration < 0.0 {
        for (bit, channel, mode) in [
            (
                0u32,
                AutoRateChannel::Transparent,
                Some(((word0 >> 3) & 3) as i32),
            ),
            (
                5,
                AutoRateChannel::ColorRate,
                Some(((word0 >> 8) & 3) as i32),
            ),
            (10, AutoRateChannel::Scale, None),
            (13, AutoRateChannel::PaletteMorph, Some(-1)),
            (16, AutoRateChannel::Visibility, None),
        ] {
            if word0 & (1 << bit) != 0 {
                actions.push(AutoRateAction::Stop(AutoRateStop {
                    channel,
                    with_child,
                    mode,
                }));
            }
        }
    } else {
        // Colour rate: an optional three-lane start, then a three-lane end.
        if word0 & 0x2 != 0 {
            let from = if word0 & 0x1 != 0 {
                let value = vector(args, at).map_err(|_| unimplemented)?;
                at += 3;
                Some(AutoRateValue::Vector(value))
            } else {
                None
            };
            let to = vector(args, at).map_err(|_| unimplemented)?;
            at += 3;
            actions.push(AutoRateAction::Play(AutoRatePlay {
                channel: AutoRateChannel::ColorRate,
                with_child,
                flags: shared | ((word0 >> 2) & 1) | 0x0E,
                mode: Some(((word0 >> 3) & 3) as u8),
                duration,
                from,
                to: AutoRateValue::Vector(to),
                palette: None,
                name,
            }));
        }
        // Transparency: an optional start lane, then an end lane.
        if word0 & 0x40 != 0 {
            let from = if word0 & 0x20 != 0 {
                let value = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
                at += 1;
                Some(AutoRateValue::Scalar(value))
            } else {
                None
            };
            let to = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
            at += 1;
            actions.push(AutoRateAction::Play(AutoRatePlay {
                channel: AutoRateChannel::Transparent,
                with_child,
                flags: shared | ((word0 >> 7) & 1),
                mode: Some(((word0 >> 8) & 3) as u8),
                duration,
                from,
                to: AutoRateValue::Scalar(to),
                palette: None,
                name,
            }));
        }
        // Scale: an optional three-lane start, then a three-lane end.
        if word0 & 0x800 != 0 {
            let from = if word0 & 0x400 != 0 {
                let value = vector(args, at).map_err(|_| unimplemented)?;
                at += 3;
                Some(AutoRateValue::Vector(value))
            } else {
                None
            };
            let to = vector(args, at).map_err(|_| unimplemented)?;
            at += 3;
            actions.push(AutoRateAction::Play(AutoRatePlay {
                channel: AutoRateChannel::Scale,
                with_child,
                flags: shared | ((word0 >> 12) & 1) | 0x0E,
                mode: None,
                duration,
                from,
                to: AutoRateValue::Vector(to),
                palette: None,
                name,
            }));
        }
        // Palette morph: an optional start lane, then an end lane and the
        // palette selector word.
        if word0 & 0x4000 != 0 {
            let from = if word0 & 0x2000 != 0 {
                let value = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
                at += 1;
                Some(AutoRateValue::Scalar(value))
            } else {
                None
            };
            let to = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
            let palette = args.word(at + 1).map_err(|_| unimplemented)?;
            at += 2;
            actions.push(AutoRateAction::Play(AutoRatePlay {
                channel: AutoRateChannel::PaletteMorph,
                with_child,
                flags: shared | ((word0 >> 15) & 1),
                mode: None,
                duration,
                from,
                to: AutoRateValue::Scalar(to),
                palette: Some(palette),
                name,
            }));
        }

        if word0 & 0x2_0000 != 0 {
            let from = if word0 & 0x1_0000 != 0 {
                let value = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
                at += 1;
                Some(AutoRateValue::Scalar(value))
            } else {
                None
            };
            let to = f32::from_bits(args.word(at).map_err(|_| unimplemented)?);
            at += 1;
            actions.push(AutoRateAction::Play(AutoRatePlay {
                channel: AutoRateChannel::Visibility,
                with_child,
                flags: shared | ((word0 >> 18) & 1),
                mode: None,
                duration,
                from,
                to: AutoRateValue::Scalar(to),
                palette: None,
                name,
            }));
        }
    }
    mutation.words_consumed = at;
    if !actions.is_empty() {
        mutation.requests.push(ActorRequest::AutoRate {
            actor,
            actions: actions.clone(),
        });
        mutation.call(Call::AutoRate { actor, actions });
    }
    Ok(mutation)
}

pub fn command_33(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x33,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2056, 0));
    };
    if !view.actor(actor).is_some_and(|actor| actor.option_class) {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2056, 0));
    }
    let word = args.word(cursor).map_err(|_| unimplemented)?;
    let mut consumed = cursor + 1;
    if args.argument & 2 != 0 {
        mutation.call(Call::SetEyeBallNumber {
            actor,
            number: (word & 3) as u8,
        });
    }
    if args.argument & 4 != 0 {
        let selector = ((word >> 8) & 0xFF) as u8;
        match selector {
            0..=2 => mutation.call(Call::SetEyeMoveType {
                actor,
                kind: selector,
            }),
            3 => {
                let speed = f32::from_bits(args.word(cursor + 1).map_err(|_| unimplemented)?);
                consumed = cursor + 2;
                mutation.call(Call::SetEyeMoveManual {
                    actor,
                    direction: [
                        f32::from(((word >> 16) & 0xFF) as u8 as i8),
                        f32::from(((word >> 24) & 0xFF) as u8 as i8),
                    ],
                    speed,
                });
            }
            4 => mutation.call(Call::SetEyeMoveType { actor, kind: 3 }),
            5 => mutation.call(Call::SetEyeMoveType { actor, kind: 4 }),
            _ => {}
        }
    }
    mutation.words_consumed = consumed;
    Ok(mutation)
}

pub fn command_34(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x34,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2121, 0));
    };
    if !view.actor(actor).is_some_and(|actor| actor.option_class) {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2121, 0));
    }
    let word0 = args.word(cursor).map_err(|_| unimplemented)?;
    let word1 = args.word(cursor + 1).map_err(|_| unimplemented)?;
    mutation.words_consumed = cursor + 2;
    let face = (word0 & 0xFF) as u8;
    if face != 0xFF {
        mutation.write(Target::Option(actor), 0x2C5, FieldValue::U8(face));
    }
    let blink = ((word0 >> 8) & 0xFF) as u8;
    if blink != 0xFF {
        mutation.call(Call::BlinkControl {
            actor,
            mode: blink,
            duration: 0.5 * f32::from(((word1 >> 16) & 0xFF) as u8),
        });
    }
    let mouth = ((word0 >> 16) & 0xFF) as u8;
    if mouth != 0xFF {
        mutation.call(Call::MouthControl {
            actor,
            kind: mouth,
            first: (word1 & 0xFF) as u8,
            second: ((word1 >> 8) & 0xFF) as u8,
        });
    }
    Ok(mutation)
}

pub fn command_35(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x35,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2163, CHARACTER_ERROR));
    };
    let mask = args.word(cursor).map_err(|_| unimplemented)?;
    let mut at = cursor + 1;
    let mut triggers: Vec<LifeTriggerEntry> = Vec::new();
    if mask != 0 {
        for bit in 0u8..32 {
            if mask & (1u32 << bit) == 0 {
                continue;
            }
            match bit {
                0 => {
                    let value = args.word(at).map_err(|_| unimplemented)?;
                    at += 1;
                    triggers.push(LifeTriggerEntry {
                        bit,
                        trigger: LifeTrigger::Timer {
                            seconds: value as f32,
                        },
                    });
                }
                1..=4 => {
                    let word = args.word(at).map_err(|_| unimplemented)?;
                    at += 1;
                    let (mut number, mut variant) = (word & 0xFFFF, (word >> 16) & 0xFF);
                    if number != 0 {
                        (number, variant) =
                            view.resolve(number, variant).map_err(|_| unimplemented)?;
                    }
                    if number == 0 {
                        number = actor.number;
                    }
                    if variant == 0 {
                        variant = actor.variant;
                    }
                    let condition = match bit {
                        1 => 0x0001u16,
                        2 => 0x0020,
                        3 => 0x0010,
                        _ => 0x0080,
                    };
                    triggers.push(LifeTriggerEntry {
                        bit,
                        trigger: LifeTrigger::While {
                            character: (number, variant),
                            condition,
                        },
                    });
                }
                _ => {}
            }
        }
    }
    mutation.words_consumed = at;
    mutation.request(
        ActorRequest::LifeController(LifeController {
            actor,
            inhibit_delete: args.argument & 0x10 != 0,
            mask,
            triggers,
        }),
        0x35,
        SubMode::Operand {
            word: cursor,
            shift: 0,
            mask: 0xFFFF_FFFF,
            value: mask,
        },
    );
    Ok(mutation)
}

pub fn command_36(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x36,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2258, CHARACTER_ERROR));
    };
    let word0 = args.word(cursor).map_err(|_| unimplemented)?;
    let (name, next) =
        node_name(args, (args.argument >> 1) & 3, cursor + 1).map_err(|_| unimplemented)?;
    mutation.words_consumed = next;
    if matches!(name, NodeName::None) && !view.actor(actor).is_some_and(|actor| actor.handler) {
    } else if !matches!(name, NodeName::None)
        && !view.actor(actor).is_some_and(|actor| actor.handler)
    {
        return Ok(mutation.fail(2281, 10009));
    }
    let selector = ((word0 >> 16) & 0xFF) as u8;
    let query = match selector {
        0 => NodeQuery::DrawFlags,
        1..=3 => NodeQuery::WorldPosition(selector - 1),
        4..=6 => NodeQuery::LocalPosition(selector - 4),
        7..=9 => NodeQuery::WorldEuler(selector - 7),
        10..=12 => NodeQuery::LocalEuler(selector - 10),
        14 => NodeQuery::AnimationSignal,
        // USA2CFA38 / table entry 13 -> 2CFBE8: the result stays 0 and is
        // still combined and written.
        _ => NodeQuery::None,
    };
    let combine = match (args.argument >> 2) & 7 {
        1 => QueryCombine::Add,
        2 => QueryCombine::ReverseSubtract,
        3 => QueryCombine::Multiply,
        4 => QueryCombine::Divide,
        5 => QueryCombine::Modulo,
        6 => QueryCombine::And,
        7 => QueryCombine::Or,
        _ => QueryCombine::Replace,
    };
    let value_id = (word0 & 0xFFFF) as u16;
    // USA2CFBFC reads the destination once, after the node query; the
    // QueryNode consumer performs that read.
    mutation.call(Call::QueryNode {
        actor,
        name,
        query,
        combine,
        value_id,
    });
    Ok(mutation)
}

fn two_bit_setting(value: u32) -> Option<bool> {
    match value & 3 {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

pub fn command_37(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x37,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2394, CHARACTER_ERROR));
    };
    let handler = view.actor(actor).is_some_and(|actor| actor.handler);
    let word0 = args.word(cursor).map_err(|_| unimplemented)?;
    let mut at = cursor + 1;
    let id = (word0 & 0xFFFF) as u16;
    let family = (word0 >> 16) & 0xFF;
    let sub = (word0 >> 24) & 0xFF;
    let mut actions: Vec<ChrEffect> = Vec::new();

    match family {
        1 => {
            let settings_word = match sub {
                1 => {
                    let mut nodes = [NodeName::None; 2];
                    for (lane, shift) in [(0usize, 1u8), (1, 3)] {
                        let (name, next) = node_name(args, (args.argument >> shift) & 3, at)
                            .map_err(|_| unimplemented)?;
                        at = next;
                        if !matches!(name, NodeName::None) && !handler {
                            mutation.words_consumed = at;
                            return Ok(mutation.fail(2440, 10009));
                        }
                        if let Some(slot) = nodes.get_mut(lane) {
                            *slot = name;
                        }
                    }
                    let word1 = args.word(at).map_err(|_| unimplemented)?;
                    if (word1 >> 24) & 1 == 0 {
                        mutation.words_consumed = at + 1;
                        return Ok(mutation.fail(2451, 10027));
                    }
                    let word2 = args.word(at + 1).map_err(|_| unimplemented)?;
                    at += 2;
                    let extra = if args.argument & 0x20 != 0 {
                        let first = args.word(at).map_err(|_| unimplemented)?;
                        let second = args.word(at + 1).map_err(|_| unimplemented)?;
                        at += 2;
                        Some((first, second))
                    } else {
                        None
                    };
                    actions.push(ChrEffect::CreateTail {
                        id,
                        nodes,
                        param: TailObjectParam {
                            zero: 0,
                            extra,
                            width: word1 & 0xFF,
                            length: (word1 >> 8) & 0xFF,
                            colour_a: word2,
                            colour_b: word2,
                            kind: ((word1 >> 16) & 0xFF) as u8,
                            reserved: 0,
                        },
                    });
                    Some(word1)
                }
                2 => {
                    let word1 = args.word(at).map_err(|_| unimplemented)?;
                    at += 1;
                    actions.push(ChrEffect::Delete {
                        kind: ChrEffectKind::Tail,
                        id,
                    });
                    Some(word1)
                }
                3 => {
                    let word1 = args.word(at).map_err(|_| unimplemented)?;
                    at += 1;
                    actions.push(ChrEffect::ClearTailPoints { id });
                    Some(word1)
                }
                0 => {
                    let word1 = args.word(at).map_err(|_| unimplemented)?;
                    at += 1;
                    Some(word1)
                }
                // USA2CEFF0 -> 2CF310: any other sub applies the settings
                // from `word0` itself, with the cursor still on word 1.
                _ => Some(word0),
            };
            if let Some(word) = settings_word {
                actions.push(ChrEffect::TailSettings {
                    id,
                    settings: TailSettings {
                        enabled: two_bit_setting(word >> 26),
                        virtual_9c: two_bit_setting(word >> 28),
                        no_draw: two_bit_setting(word >> 30),
                    },
                });
            }
        }
        2 => {
            let settings_word = match sub {
                1 => {
                    let (name, next) =
                        node_name(args, (args.argument >> 1) & 3, at).map_err(|_| unimplemented)?;
                    at = next;
                    if !matches!(name, NodeName::None) && !handler {
                        mutation.words_consumed = at;
                        return Ok(mutation.fail(2582, 10009));
                    }
                    let word1 = args.word(at).map_err(|_| unimplemented)?;
                    at += 1;
                    // USA2CF51C..2CF534: a zero level byte is taken as 1, so
                    // the filter is created with shape 0.
                    let low = (word1 & 0xFF) as u8;
                    actions.push(ChrEffect::CreateMosaic {
                        id,
                        name,
                        level: low.max(1) - 1,
                    });
                    word1
                }
                2 => {
                    let word1 = args.word(at).map_err(|_| unimplemented)?;
                    at += 1;
                    actions.push(ChrEffect::Delete {
                        kind: ChrEffectKind::Mosaic,
                        id,
                    });
                    word1
                }
                0 => {
                    let word1 = args.word(at).map_err(|_| unimplemented)?;
                    at += 1;
                    word1
                }
                // Any other sub reaches the settings with `word0` itself and
                // the cursor still on word 1.
                _ => word0,
            };
            let next = args.word(at).map_err(|_| unimplemented)?;
            at += 1;
            actions.push(ChrEffect::MosaicSettings {
                id,
                settings: MosaicSettings {
                    level: match (settings_word >> 8) & 0xFF {
                        0 => None,
                        value => Some((value - 1) as u8),
                    },
                    field_27c: match (settings_word >> 16) & 0xFFFF {
                        0xFFFF => None,
                        value => Some(value as f32),
                    },
                    field_26c: match next & 0xFFFF {
                        0 => None,
                        value => Some(value as f32),
                    },
                    field_270: match (next >> 16) & 0xFFFF {
                        0 => None,
                        value => Some(value as f32),
                    },
                },
            });
        }
        0xFF => match sub {
            1 => actions.push(ChrEffect::SetSecondRecordFlag { value: true }),
            2 => actions.push(ChrEffect::SetSecondRecordFlag { value: false }),
            _ => {}
        },
        _ => {}
    }
    mutation.words_consumed = at;
    if !actions.is_empty() {
        // Families 1 (tail), 2 (mosaic, 2CF450) and 0xFF all reach the
        // character's CChrEffectManager.
        mutation.requests.push(ActorRequest::ChrEffect {
            actor,
            actions: actions.clone(),
        });
        mutation.call(Call::ChrEffect { actor, actions });
    }
    Ok(mutation)
}

pub fn command_38(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x38,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2705, CHARACTER_ERROR));
    };
    if !view.actor(actor).is_some_and(|actor| actor.handler) {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2710, CHARACTER_ERROR));
    }
    let (name, next) =
        node_name(args, (args.argument >> 1) & 3, cursor).map_err(|_| unimplemented)?;
    let control = args.word(next).map_err(|_| unimplemented)?;
    let high = control >> 16;
    let mut request = position_code(
        args,
        (high & 3) as u8,
        ((high >> 2) & 3) as u8,
        ((high >> 4) & 3) as u8,
        (high >> 6) & 1 != 0,
        next + 1,
    )
    .map_err(|_| unimplemented)?;

    request.character = request
        .character
        .map(|(number, variant)| view.resolve(number, variant))
        .transpose()
        .map_err(|_| unimplemented)?;
    mutation.words_consumed = next + 1 + request.words;
    mutation.call(Call::Particle {
        actor,
        name,
        id: (control & 0xFFFF) as u16,
        position: request,
    });
    Ok(mutation)
}

pub fn command_39(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x39,
        mode: SubMode::Whole,
    };
    let mut mutation = WorldMutation::new(None);
    let count = usize::from(args.argument & 0x1F);
    let release = (args.argument >> 7) & 1 != 0;
    if release && count == 0 {
        mutation.call(Call::EventLeaveEnterAll {});
    } else {
        for index in 0..count {
            let word = args.word(index).map_err(|_| unimplemented)?;
            let (number, variant) = if word & 0xFFFF == 0 {
                (
                    u32::from(args.default_character),
                    u32::from(args.default_variant),
                )
            } else {
                (word & 0xFFFF, word >> 16)
            };
            mutation.call(Call::EventLeaveCharacter {
                character: view.resolve(number, variant).map_err(|_| unimplemented)?,
                release,
            });
        }
        mutation.words_consumed = count;
    }
    match (args.argument >> 5) & 3 {
        1 => mutation.write(Target::EventLeaveManager, 0x3FA, FieldValue::U8(0)),
        2 => mutation.write(Target::EventLeaveManager, 0x3FA, FieldValue::U8(1)),
        _ => {}
    }
    Ok(mutation)
}

pub fn command_3a(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x3a,
        mode: SubMode::Whole,
    };
    let word0 = args.word(0).map_err(|_| unimplemented)?;

    let (number, variant) = if args.argument & 1 == 0 {
        (
            u32::from(args.default_character),
            u32::from(args.default_variant),
        )
    } else {
        let word = args.word(1).map_err(|_| unimplemented)?;
        (word & 0xFFFF, (word >> 16) & 0xFF)
    };
    let (number, variant) = view.resolve(number, variant).map_err(|_| unimplemented)?;
    let target = view.find(number, variant);
    let mut at = 1 + usize::from(args.argument & 1 != 0);
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = at;
        return Ok(mutation.fail(2822, CHARACTER_ERROR));
    };
    let index = (word0 & 0xFF) as u8;
    if index >= 4 {
        mutation.words_consumed = at;
        return Ok(mutation);
    }
    let (node, next) = node_name(args, (args.argument >> 1) & 3, at).map_err(|_| unimplemented)?;
    at = next;
    let (target_number, target_variant) = if args.argument & 8 == 0 {
        (
            u32::from(args.default_character),
            u32::from(args.default_variant),
        )
    } else {
        let word = args.word(at).map_err(|_| unimplemented)?;
        at += 1;
        (word & 0xFFFF, (word >> 16) & 0xFF)
    };
    let (target_name, next) =
        node_name(args, (args.argument >> 4) & 3, at).map_err(|_| unimplemented)?;
    at = next;
    let offset = if word0 & 0x0008_0000 != 0 {
        let value = vector(args, at).map_err(|_| unimplemented)?;
        at += 3;
        value
    } else {
        Vector3::ZERO
    };
    let posture = if word0 & 0x0020_0000 != 0 {
        let value = vector(args, at).map_err(|_| unimplemented)?;
        at += 3;
        Some(value)
    } else {
        None
    };
    let operation = match (word0 >> 8) & 0xFF {
        0 => CaptureOperation::Connect {
            target: view
                .resolve(target_number, target_variant)
                .map_err(|_| unimplemented)?,
            name: target_name,
        },
        1 => CaptureOperation::Release {
            restore_node: word0 & 0x0400_0000 != 0,
        },
        _ => CaptureOperation::None,
    };
    mutation.words_consumed = at;
    mutation.request(
        ActorRequest::Capture(CaptureSetup {
            actor,
            index,
            node,
            offset,
            // 2CE940/2CEA08: the rotate and alternate-product bits are
            // cleared when their offset or posture is absent.
            offset_flag: word0 & 0x0018_0000 == 0x0018_0000,
            posture,
            posture_flag: word0 & 0x0060_0000 == 0x0060_0000,
            extra_flag: word0 & 0x0200_0000 != 0,
            operation,
        }),
        0x3a,
        SubMode::Operand {
            word: 0,
            shift: 8,
            mask: 0xFF,
            value: (word0 >> 8) & 0xFF,
        },
    );
    Ok(mutation)
}

pub fn command_3b(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0x3b,
        mode: SubMode::Whole,
    };
    let (target, cursor) = resolve_target(args, view).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        mutation.words_consumed = cursor;
        return Ok(mutation.fail(2927, CHARACTER_ERROR));
    };
    let value = f32::from_bits(args.word(cursor).map_err(|_| unimplemented)?);
    mutation.words_consumed = cursor + 1;
    if view.actor(actor).is_some_and(|actor| actor.handler) {
        mutation.call(Call::StrongMotionBlend { actor, value });
    }
    Ok(mutation)
}

pub fn command_a0(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0xa0,
        mode: SubMode::Whole,
    };

    let target = view.find(
        u32::from(args.default_character),
        u32::from(args.default_variant),
    );
    let mut mutation = WorldMutation::new(target);
    let Some(actor) = target else {
        return Ok(mutation);
    };
    let mode = args.argument & 0x3F;
    let flag = args.argument >> 7 != 0;
    let sub_mode = SubMode::Argument {
        shift: 0,
        mask: 0x3F,
        value: mode,
    };
    let move_class = view.actor(actor).is_some_and(|actor| actor.move_class);
    match mode {
        1 => {
            if move_class {
                // USA FallStart 0x2B2B1C..30 skips operand0 and prepends the
                // live animation counter to these four source endpoints.
                let mut params = [0.0f32; 4];
                for (lane, slot) in params.iter_mut().enumerate() {
                    *slot = f32::from_bits(args.word(lane + 1).map_err(|_| unimplemented)?);
                }
                mutation.words_consumed = 5;
                mutation.fall_call(actor, FallControl::FallStart { params });
            }
        }
        4 => {
            // Collision clear precedes optional Move Change10, then the real
            // flag220 predicate. The grouped call retains that whole order.
            mutation.fall_call(actor, FallControl::Land);
        }
        5 => {
            if move_class {
                let speed = f32::from_bits(args.word(0).map_err(|_| unimplemented)?);
                mutation.words_consumed = 1;
                mutation.fall_call(actor, FallControl::JumpDown { speed });
            }
        }
        7..=9 => {
            let bit = mode - 5;
            mutation.call(Call::CharacterFlag {
                actor,
                bit,
                set: flag,
            });
        }
        3 => {
            // 2D9D28..2D9DD8: CheckComboBranch(word0 & 0xFF), the Control
            // plugin's ComboBranchCallback, SetComboBranch. The callback and
            // the branch's motion start draw on the session interpreter and
            // its Random, which this planner's caller does not hold; a
            // session script runs the arm in
            // World::battle_motion_script_command_with_interpreter.
            mutation.words_consumed = 1;
            mutation.effects.push(Effect::Unimplemented(Unimplemented {
                opcode: 0xa0,
                mode: sub_mode,
            }));
        }
        11 => {
            let word0 = args.word(0).map_err(|_| unimplemented)?;

            mutation.words_consumed = 1
                + usize::from(word0 & 0x0100_0000 != 0)
                + usize::from(word0 & 0x0600_0000 == 0x0600_0000);
            // 2DA064..2DA0DC: bit 24 names the subject in the next word
            // (number, variant byte). One that is not live returns -1 before
            // the flag220 test.
            let mut subject = actor;
            if word0 & 0x0100_0000 != 0 {
                let word = args.word(1).map_err(|_| unimplemented)?;
                let (number, variant) = view
                    .resolve(word & 0xFFFF, (word >> 16) & 0xFF)
                    .map_err(|_| unimplemented)?;
                let Some(found) = view.find(number, variant) else {
                    return Ok(mutation);
                };
                subject = found;
            }
            if word0 & 0x0400_0000 != 0 {
                // 2DA328..2DA470: DoDamageForVolty and its event value 0x11
                // result, which also need the session interpreter.
                mutation.effects.push(Effect::Unimplemented(Unimplemented {
                    opcode: 0xa0,
                    mode: sub_mode,
                }));
            } else {
                mutation.call(Call::BattleMotion {
                    actor: subject,
                    request: BattleMotion::AttackParameter {
                        value: (word0 & 0xFF) as u8,
                    },
                });
            }
        }
        12 => {
            // 2DA4F4: `sltu a1, zero, s1` with s1 = arg >> 7 (2D9CB0).
            mutation.call(Call::BattleMotion {
                actor,
                request: BattleMotion::StatusInvincible { set: flag },
            });
        }
        13 => {
            mutation.call(Call::BattleMotion {
                actor,
                request: BattleMotion::MagicCountdownStart,
            });
        }
        _ => {}
    }
    Ok(mutation)
}

pub fn command_a1(
    _args: &DecodedArgs<'_>,
    _view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    Ok(WorldMutation::default())
}

pub fn command_e0(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0xe0,
        mode: SubMode::Whole,
    };
    let (number, variant) = args.character_id().map_err(|_| unimplemented)?;
    let cursor = args.first_word();
    let group = args.word(cursor).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(None);
    mutation.words_consumed = cursor + 1;
    mutation.call(Call::AttachLifeFlag {
        character: view.resolve(number, variant).map_err(|_| unimplemented)?,
        group: (group & 0xFFFF) as u16,
    });
    Ok(mutation)
}

pub fn command_e1(
    args: &DecodedArgs<'_>,
    _view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0xe1,
        mode: SubMode::Whole,
    };
    let word = args.word(0).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(None);
    mutation.words_consumed = 1;
    let query = match args.argument & 3 {
        0 => CharaPutQuery::Total,
        1 => CharaPutQuery::Live,
        2 => CharaPutQuery::DefaultLive,
        _ => CharaPutQuery::Zero,
    };
    mutation.call(Call::CharaPutQuery {
        query,
        group: ((word >> 16) & 0xFFFF) as u16,
        value_id: (word & 0xFFFF) as u16,
    });
    Ok(mutation)
}

pub fn command_e2(
    args: &DecodedArgs<'_>,
    _view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    let unimplemented = Unimplemented {
        opcode: 0xe2,
        mode: SubMode::Whole,
    };
    let word = args.word(0).map_err(|_| unimplemented)?;
    let mut mutation = WorldMutation::new(None);
    mutation.words_consumed = 1;
    mutation.call(Call::SetGroupLiveFlagNumber {
        group: ((word >> 16) & 0xFFFF) as u16,
        value_id: (word & 0xFFFF) as u16,
    });
    Ok(mutation)
}

// ---------------------------------------------------------------------------
// 5. Dispatch and coverage
// ---------------------------------------------------------------------------

/// Every opcode this module owns, in opcode order.
pub const OPCODES: &[u8] = &[
    0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0xa0, 0xa1, 0xe0, 0xe1,
    0xe2,
];

/// True when `opcode` reaches [`execute`].
pub fn owns(opcode: u8) -> bool {
    OPCODES.contains(&opcode)
}

pub fn execute(
    args: &DecodedArgs<'_>,
    view: &WorldView<'_>,
) -> Result<WorldMutation, Unimplemented> {
    match args.opcode {
        0x20 => command_20(args, view),
        0x21 => command_21(args, view),
        0x22 => command_22(args, view),
        0x23 => command_23(args, view),
        0x24 => command_24(args, view),
        0x25 => command_25(args, view),
        0x26 => command_26(args, view),
        0x27 => command_27(args, view),
        0x28 => command_28(args, view),
        0x29 => command_29(args, view),
        0x2a => command_2a(args, view),
        0x2b => command_2b(args, view),
        0x2c => command_2c(args, view),
        0x2d => command_2d(args, view),
        0x2e => command_2e(args, view),
        0x2f => command_2f(args, view),
        0x30 => command_30(args, view),
        0x31 => command_31(args, view),
        0x32 => command_32(args, view),
        0x33 => command_33(args, view),
        0x34 => command_34(args, view),
        0x35 => command_35(args, view),
        0x36 => command_36(args, view),
        0x37 => command_37(args, view),
        0x38 => command_38(args, view),
        0x39 => command_39(args, view),
        0x3a => command_3a(args, view),
        0x3b => command_3b(args, view),
        0xa0 => command_a0(args, view),
        0xa1 => command_a1(args, view),
        0xe0 => command_e0(args, view),
        0xe1 => command_e1(args, view),
        0xe2 => command_e2(args, view),
        opcode => Err(Unimplemented {
            opcode,
            mode: SubMode::Whole,
        }),
    }
}
