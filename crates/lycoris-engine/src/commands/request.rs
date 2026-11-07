//! Typed requests the interpreter hands a `PlaybackSession`.
//!
//! The interpreter owns script state only. Everything that touches the world —
//! actors, cameras, dialogue, audio, effects, map loading — leaves as a request
//! carrying the decoded command, so a trace records the exact command order for
//! every opcode even where the semantics are not ported yet.
//!
//! Only the fields this port has *evidence* for are decoded into named
//! members. The rest travel as the operand words the engine's handler would
//! read, under [`super::DecodedCommand`]; inventing a field layout for a
//! handler nobody has transcribed would be exactly the "recorded guess" the
//! migration plan forbids.
use super::{
    DecodedCommand,
    table::{CommandFamily, CommandRoute},
};

/// Where a request came from, so a session can attribute it without carrying
/// the interpreter's borrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RequestOrigin {
    pub tick: u64,
    pub slot: usize,
    /// The slot's `SCR_DATA+0x00` low nibble.
    pub mode: u8,
    /// The slot's `SCR_DATA+0x04`.
    pub script: u32,
}

macro_rules! family_request {
    ($($name:ident => $doc:literal),* $(,)?) => {
        $(
            #[doc = $doc]
            #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
            pub struct $name {
                pub origin: RequestOrigin,
                pub command: DecodedCommand,
            }
        )*
    };
}

family_request! {
    ActorCommand => "A character/actor command (`0x20`-`0x3F`, `0xA0`, `0xA1`).",
    CameraCommand => "A camera command (`0x50`-`0x5F`).",
    AudioCommand => "A sound command (`0x70`-`0x7B`).",
    EffectCommand => "A sprite, primitive or 2D-effect command (`0x60`-`0x6F` except the fade).",
    MovieCommand => "`0x7C` play_movie / `0x7D` stop_movie.",
    VibrationCommand => "A pad-vibration command (`0x80`-`0x83`).",
    PersonCommand => "A person/schedule command (`0xC0`-`0xC7`).",
    BattleCommand => "A battle or party command (`0x16`-`0x18`, `0xD0`-`0xD6`).",
    CharaPutCommand => "A chara-put life/live-flag command (`0xE0`-`0xE2`).",
    InventoryCommand => "`0x19`, the item command.",
    BackgroundCommand => "A background/map command (`0x40`-`0x4F`) other than the decoded `0x40`.",
    ScriptSystemCommand => "A script/system command in `0x00`-`0x1F` this port has not ported.",
}

/// A window or dialogue command (`0x1B`, `0x88`-`0x8F`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageCommand {
    pub origin: RequestOrigin,
    pub command: DecodedCommand,

    pub resolved_character: Option<(u16, u16)>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum EngineRequest {
    LoadScriptFile {
        origin: RequestOrigin,
        id: i32,

        high_table: bool,
    },

    ReleaseScriptBuffer {
        origin: RequestOrigin,
        script: u32,
    },

    GameSpeed {
        origin: RequestOrigin,
        speed: f32,
    },

    SetSchedulePercent {
        origin: RequestOrigin,
        character: u16,
        variant: u16,
        /// The 20-bit field, unscaled — the same units the marker walk reads.
        percent_hundredths: u32,
    },

    BackgroundLoad {
        origin: RequestOrigin,
        request: crate::background::BackgroundLoad,
    },

    Fade {
        origin: RequestOrigin,
        request: crate::fade::FadeRequest,
    },

    DebugText {
        origin: RequestOrigin,
        command: DecodedCommand,
        layout: Option<crate::debug_text::Layout>,
        output: Option<crate::debug_text::Output>,
        value: Option<u32>,
    },

    Equipment {
        origin: RequestOrigin,
        request: crate::equipment::EquipmentRequest,
    },

    HeadLook {
        origin: RequestOrigin,
        character: u16,
        variant: u16,
        request: crate::head_look::HeadLookCommand,
    },

    WorldClock {
        origin: RequestOrigin,
        request: crate::world::clock::ClockCommand,
        event_value: Option<i32>,
    },
    Actor(ActorCommand),
    Camera(CameraCommand),
    Message(MessageCommand),
    Audio(AudioCommand),
    Effect(EffectCommand),
    Movie(MovieCommand),
    Vibration(VibrationCommand),
    Person(PersonCommand),
    Battle(BattleCommand),
    CharaPut(CharaPutCommand),
    Inventory(InventoryCommand),
    Background(BackgroundCommand),
    ScriptSystem(ScriptSystemCommand),
}

impl EngineRequest {
    /// Route a command this port only decodes to its family request.
    ///
    /// `0x16`-`0x18` are grouped with `0xD0`-`0xD6` because the audit lists
    /// them together as the battle/party set; every other range follows
    /// [`CommandFamily`].
    pub fn from_family(origin: RequestOrigin, command: DecodedCommand) -> Self {
        if matches!(command.opcode, 0x16..=0x18) {
            return Self::Battle(BattleCommand { origin, command });
        }
        match command.info().family {
            CommandFamily::Actor => Self::Actor(ActorCommand { origin, command }),
            CommandFamily::Camera => Self::Camera(CameraCommand { origin, command }),
            CommandFamily::Message => Self::Message(MessageCommand {
                origin,
                command,
                resolved_character: None,
            }),
            CommandFamily::Audio => Self::Audio(AudioCommand { origin, command }),
            CommandFamily::Effect | CommandFamily::Fade => {
                Self::Effect(EffectCommand { origin, command })
            }
            CommandFamily::Movie => Self::Movie(MovieCommand { origin, command }),
            CommandFamily::Vibration => Self::Vibration(VibrationCommand { origin, command }),
            CommandFamily::Person => Self::Person(PersonCommand { origin, command }),
            CommandFamily::Battle => Self::Battle(BattleCommand { origin, command }),
            CommandFamily::CharaPut => Self::CharaPut(CharaPutCommand { origin, command }),
            CommandFamily::Inventory | CommandFamily::Equipment => {
                Self::Inventory(InventoryCommand { origin, command })
            }
            CommandFamily::Background => Self::Background(BackgroundCommand { origin, command }),
            CommandFamily::Script => Self::ScriptSystem(ScriptSystemCommand { origin, command }),
        }
    }

    /// The family label a trace prints.
    pub fn family(&self) -> CommandFamily {
        match self {
            Self::LoadScriptFile { .. }
            | Self::ReleaseScriptBuffer { .. }
            | Self::GameSpeed { .. }
            | Self::ScriptSystem(_) => CommandFamily::Script,
            Self::SetSchedulePercent { .. } | Self::Person(_) => CommandFamily::Person,
            // `0x11`/`0x12`/`0x13` are `CommandFamily::Script` rows and `0xC5`
            // is a `Person` row; the request keeps each opcode's own family so
            // the per-family counters stay comparable with earlier runs.
            Self::WorldClock { request, .. } => match request {
                crate::world::clock::ClockCommand::Transition(_) => CommandFamily::Person,
                _ => CommandFamily::Script,
            },
            Self::BackgroundLoad { .. } | Self::Background(_) => CommandFamily::Background,
            Self::Fade { .. } => CommandFamily::Fade,
            Self::Equipment { .. } => CommandFamily::Equipment,

            Self::HeadLook { .. } | Self::Actor(_) => CommandFamily::Actor,
            Self::Camera(_) => CommandFamily::Camera,
            Self::DebugText { .. } => CommandFamily::Message,
            Self::Message(_) => CommandFamily::Message,
            Self::Audio(_) => CommandFamily::Audio,
            Self::Effect(_) => CommandFamily::Effect,
            Self::Movie(_) => CommandFamily::Movie,
            Self::Vibration(_) => CommandFamily::Vibration,
            Self::Battle(_) => CommandFamily::Battle,
            Self::CharaPut(_) => CommandFamily::CharaPut,
            Self::Inventory(_) => CommandFamily::Inventory,
        }
    }

    /// The command behind a family request, when there is one.
    pub fn command(&self) -> Option<&DecodedCommand> {
        match self {
            Self::Actor(request) => Some(&request.command),
            Self::Camera(request) => Some(&request.command),
            Self::DebugText { command, .. } => Some(command),
            Self::Message(request) => Some(&request.command),
            Self::Audio(request) => Some(&request.command),
            Self::Effect(request) => Some(&request.command),
            Self::Movie(request) => Some(&request.command),
            Self::Vibration(request) => Some(&request.command),
            Self::Person(request) => Some(&request.command),
            Self::Battle(request) => Some(&request.command),
            Self::CharaPut(request) => Some(&request.command),
            Self::Inventory(request) => Some(&request.command),
            Self::Background(request) => Some(&request.command),
            Self::ScriptSystem(request) => Some(&request.command),
            _ => None,
        }
    }

    /// The opcode route behind this request; this is not native completion.
    pub fn route(&self) -> Option<CommandRoute> {
        self.command().map(|command| command.info().route)
    }
}
