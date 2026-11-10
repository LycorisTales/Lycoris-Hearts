pub mod balloon;
pub mod bustup;
pub mod camp_windows;
pub mod clock_window;
pub mod command;
pub mod event_item_replace;
pub mod event_party;
pub mod field_item_get;
pub mod friend_dictionary_window;
pub mod item_select_data;
pub mod item_select_window;
pub mod item_window;
pub mod layout;
pub(crate) mod list_navigation;
pub mod live;
pub mod lottery_window;
pub mod mission_window;
pub mod obi;
pub mod packet;
pub mod paf;
pub mod save_load_window;
pub mod talk;
pub mod text_pool;
pub mod tokens;
pub mod training_window;
pub mod warp;
pub mod window;
pub mod window_camp;
pub mod window_items;
pub mod window_link;
pub mod window_manager;

pub use balloon::{
    Balloon, BalloonKind, BalloonOutcome, BalloonRuntime, BalloonSe, BalloonSeReason,
    BalloonSnapshot, BalloonStep,
};
pub use bustup::{Bustup, BustupMode, BustupRefusal, BustupRuntime, BustupSnapshot};
pub use command::{AttachMode, BustupDisplay, TalkRmfRequest, WindowModeRequest};
pub use layout::{
    Advance, Dimensions, FixedPitch, FontMetrics, GlyphMetrics, LaidPage, Line, PageStyle,
    SpacingTable, centre_x, glyph_box, line_height,
};
pub use live::{
    EeMemory, LiveBustupControl, LiveLimits, LiveMessageData, LiveMessageState, LiveNameWindow,
    LiveRmf, LiveSprite, LiveTalk, LiveTalkControl,
};
pub use obi::{OBI_RAMP_FULL, OBI_TRAVEL, OBI_WINDOW, ObiState, ObiWindow};
pub use packet::{MessagePacket, PageSpec, SpeakerEntry};
pub use talk::{
    FAST_FORWARD_CHARS, FRAME_BUDGET, MessageEvent, PAD_CONFIRM, PadInput, TalkConfig, TalkRuntime,
    WindowState,
};
pub use tokens::{Token, TokenKind, walk_tokens};
pub use window::{
    MessageBoxParam, MessageBoxWindow, WindowClass, WindowDispatch, WindowInput, WindowParam,
    WindowProcess, WindowProcessState, WindowSe, WindowSeReason, WindowSend,
};
pub use window_camp::{BaseState, CampStyleWindow, MapNameWindow, camp_state};
pub use window_manager::{RefusalReason, WindowRefusal, WindowRuntime, WindowTransition};

/// `Arc<BTreeMap<u16, Arc<[u8]>>>` written once per allocation, with every
/// packet inside it going through [`crate::snapshot::SharedBytes`].
pub struct SharedPacketMap;

type PacketMap = std::collections::BTreeMap<u16, std::sync::Arc<[u8]>>;

impl serde_with::SerializeAs<std::sync::Arc<PacketMap>> for SharedPacketMap {
    fn serialize_as<S: serde::Serializer>(
        source: &std::sync::Arc<PacketMap>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let (id, first) = lycoris_core::snapshot::write_id(lycoris_core::snapshot::address(source));
        let value = first.then(|| {
            serde_with::ser::SerializeAsWrap::<
                PacketMap,
                std::collections::BTreeMap<serde_with::Same, crate::snapshot::SharedBytes>,
            >::new(&**source)
        });
        lycoris_core::snapshot::serialize_shared(serializer, id, value.as_ref())
    }
}

impl<'de> serde_with::DeserializeAs<'de, std::sync::Arc<PacketMap>> for SharedPacketMap {
    fn deserialize_as<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<std::sync::Arc<PacketMap>, D::Error> {
        let (id, value): (
            u32,
            Option<
                serde_with::de::DeserializeAsWrap<
                    PacketMap,
                    std::collections::BTreeMap<serde_with::Same, crate::snapshot::SharedBytes>,
                >,
            >,
        ) = lycoris_core::snapshot::deserialize_shared(deserializer)?;
        match value {
            Some(map) => {
                let value = std::sync::Arc::new(map.into_inner());
                lycoris_core::snapshot::remember(id, &value);
                Ok(value)
            }
            None => lycoris_core::snapshot::recall(id),
        }
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageAsset {
    /// The complete RMF file whose packet and local resources are selected.
    /// A legacy packet-only fixture leaves this absent.
    #[serde_as(as = "Option<crate::snapshot::SharedBytes>")]
    pub resource_bytes: Option<std::sync::Arc<[u8]>>,

    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub packet: std::sync::Arc<[u8]>,
    /// Packets named by source modes 2/3 in this packet's `0E 4E` records.
    #[serde_as(as = "SharedPacketMap")]
    pub simple_packets: std::sync::Arc<std::collections::BTreeMap<u16, std::sync::Arc<[u8]>>>,

    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub local_tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
    /// The build-qualified packet-table layout the provider resolved.
    pub table_base: Option<lycoris_formats::rmf::TableBase>,
}

impl MessageAsset {
    /// Default-compatible answer for providers that expose only one packet.
    #[must_use]
    pub fn packet_only(packet: std::sync::Arc<[u8]>) -> Self {
        Self {
            resource_bytes: None,
            packet,
            simple_packets: std::sync::Arc::new(std::collections::BTreeMap::new()),
            local_tiles: None,
            table_base: None,
        }
    }

    #[must_use]
    pub fn simple_packet(&self, packet: u16) -> Option<&std::sync::Arc<[u8]>> {
        self.simple_packets.get(&packet)
    }
}

/// A structured message-runtime observation. Every variant carries the engine
/// address whose behaviour is not reproduced, so a report can be read without
/// this file.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MessageDiagnostic {
    /// A record the engine simulates and this port does not.
    RecordUnsimulated {
        /// `message.record.unsimulated`.
        #[serde_as(as = "crate::snapshot::StaticStr")]
        code: crate::snapshot::StaticName,
        /// The `_Cb*` label from `ms_pCommandFuncTable`'s dispatch index.
        #[serde_as(as = "crate::snapshot::StaticStr")]
        callback: crate::snapshot::StaticName,
        dispatch: u8,
        /// Byte offset of the record inside the packet.
        offset: usize,

        #[serde_as(as = "crate::snapshot::StaticStr")]
        note: crate::snapshot::StaticName,
    },
    /// A record whose declared size runs past the end of the stream.
    RecordTruncated {
        #[serde_as(as = "crate::snapshot::StaticStr")]
        code: crate::snapshot::StaticName,
        offset: usize,
        declared_size: usize,
        available: usize,
    },

    SpeakerOutOfRange {
        #[serde_as(as = "crate::snapshot::StaticStr")]
        code: crate::snapshot::StaticName,
        offset: usize,
        selector: u16,
        speaker_count: usize,
    },
    /// A glyph whose id has no character in the supplied table, so a measured
    /// width is a lower bound.
    GlyphUnmapped {
        #[serde_as(as = "crate::snapshot::StaticStr")]
        code: crate::snapshot::StaticName,
        word: u16,
    },

    PacketDoesNotOpenWithSentence {
        #[serde_as(as = "crate::snapshot::StaticStr")]
        code: crate::snapshot::StaticName,
        packet: usize,
    },

    NamePacketUnresolved {
        #[serde_as(as = "crate::snapshot::StaticStr")]
        code: crate::snapshot::StaticName,
        packet: u16,
    },
    /// The packet's speaker word puts the command stream (`packet + 8 +
    /// (word << 2)`, 32-bit) outside the packet's bytes, so it has no tokens.
    StreamOutsidePacket {
        #[serde_as(as = "crate::snapshot::StaticStr")]
        code: crate::snapshot::StaticName,
        packet: usize,
        speaker_word: u32,
        packet_bytes: usize,
    },
}

impl MessageDiagnostic {
    /// The stable diagnostic code, for reports and for test assertions.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::RecordUnsimulated { code, .. }
            | Self::RecordTruncated { code, .. }
            | Self::SpeakerOutOfRange { code, .. }
            | Self::GlyphUnmapped { code, .. }
            | Self::PacketDoesNotOpenWithSentence { code, .. }
            | Self::NamePacketUnresolved { code, .. }
            | Self::StreamOutsidePacket { code, .. } => code,
        }
    }
}

/// The tick publication: everything a presentation or overlay pass needs from
/// the message runtime, with no borrow of the packet it came from.
///
/// This is the message half of `TickSnapshot` (`rust_port_plan.md` section 3):
/// the session publishes one per Run, the overlay pass consumes it through
/// `lycoris_render::text_layout`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MessageSnapshot {
    pub tick: u64,

    pub file_slot: i8,

    pub packet: u16,

    pub text_slot: i32,
    /// `gpCTMessage`'s slots and glyph cells as digest words
    /// ([`text_pool::TextPool::digest_words`]), shared by every text user.
    #[serde(default)]
    pub text_pool_words: Vec<u32>,
    /// Which `0F x5` page is live, if any.
    pub page: Option<usize>,
    /// Drawn tokens revealed so far — glyphs *and* `01` spaces, the two that
    /// spend budget.
    pub revealed: usize,
    /// The page's drawn-token total.
    pub total: usize,

    pub signal: u16,

    pub wait_remaining: f32,

    pub wait_flags: u8,

    pub skip_lock: u8,

    pub waiting: bool,

    pub cursor: Option<f32>,

    pub speaker: Option<(usize, SpeakerEntry)>,
    /// The live message template's colour (`_MES_DATA+0x00`) and dimensions.
    pub style: PageStyle,
    /// Bust-up state per speaker index, in speaker-table order.
    pub portraits: Vec<PortraitState>,

    pub camera_side: Vec<i8>,

    pub name_window: Option<NameWindow>,

    pub box_extent: [i32; 2],

    pub ended: bool,

    pub obi: ObiState,

    pub windows: window::WindowsSnapshot,

    pub balloon: balloon::BalloonSnapshot,

    pub balloon_options: Vec<LaidPage>,

    pub bustup: bustup::BustupSnapshot,
}

impl MessageSnapshot {
    #[must_use]
    pub fn window_open(&self) -> bool {
        self.file_slot != -1
    }

    #[must_use]
    pub fn blocking(&self, trigger_flags: u16) -> bool {
        if !self.window_open() {
            return false;
        }
        if trigger_flags == 0 {
            return true;
        }
        self.signal < trigger_flags
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PortraitState {
    /// Index into the packet's speaker table.
    pub speaker: usize,
    pub visible: bool,

    pub create_parameter: Option<u8>,

    pub last_mode: Option<u8>,

    pub release_count: u16,

    pub direction_requests: u32,

    pub position_requests: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NameWindow {
    pub mode: u16,

    pub window: u8,
    /// `cmd[6]`, the plate's y; 96 in every shipped dialogue.
    pub y: i16,
    /// `cmd[8]`, the message id modes 2 and 3 draw.
    pub message: u16,
    /// The speaker the plate names, when one is resolved.
    pub speaker: Option<usize>,
    /// Source 1's text: SetTextCharaName2F5DB0 (from Disp2F6574) copies the
    /// speaker's live `personal+0x2C` words once, when the command runs.
    /// `None` when this session owns no personal record for the speaker.
    pub name: Option<[u16; 16]>,
    /// Voice Only on a voiced page (USA _CbNameWindow 2F2900..2F293C): the
    /// plate is sent only beside a live bust-up, at y 0xB8 and with the
    /// bust-up side flag (`param+7`) inverted.
    pub flipped: bool,
}

/// The low-two-bit source selector of [`NameWindow::mode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NameSource {
    /// Send message `0x0C` to frame the existing plate out.
    FrameOut,
    /// Resolve the current page speaker through the roster.
    Roster,

    RmfPacket,
}

impl NameWindow {
    #[must_use]
    pub const fn source(self) -> NameSource {
        match self.mode & 3 {
            0 => NameSource::FrameOut,
            1 => NameSource::Roster,
            _ => NameSource::RmfPacket,
        }
    }

    #[must_use]
    pub const fn anonymous(self) -> bool {
        self.mode & 4 != 0
    }

    #[must_use]
    pub const fn resolved_y(self) -> i16 {
        if self.y != i16::MIN {
            self.y
        } else if self.window == 5 {
            -208
        } else {
            92
        }
    }
}
