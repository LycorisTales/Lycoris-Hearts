use super::layout::{DrawKind, GlyphMetrics, LaidPage, PageStyle, SavedTextState};
use super::packet::{MessagePacket, SpeakerEntry};
use super::text_pool::{GlyphCell, TALK_TEXT_ID, TextPool, glyph_key};
use super::tokens::{Token, callback_name};
use crate::message::{MessageDiagnostic, MessageSnapshot, NameWindow, PortraitState};
use std::io;

pub const FRAME_BUDGET: i32 = 256;

pub const FAST_FORWARD_CHARS: i32 = 4;

pub const TEXT_OUT_SPEED_MASK: u32 = 0x7FFF;

pub const PAD_CONFIRM: u16 = 0x4000;

pub const VOICE_POST_DWELL: f32 = 42.0;

const NEVER: f32 = f32::MAX;

const BALLOON_TOKEN_LIMIT: usize = 512;

pub const VOICE_CHANNEL: u8 = 0x1F;
/// The bank a [`VOICE_CHANNEL`] record resolves to.
pub const VOICE_BANK: i32 = -1;

pub mod slot {

    pub const FREE: u32 = 0;

    pub const ALLOCATED: u32 = 1;

    pub const LOADING: u32 = 3;
}

pub trait VoiceSink {
    /// `speaker` is the page's speaker row, when it has one.
    fn play_voice(&mut self, page_voice: u16, speaker: Option<usize>) -> bool {
        let _ = (page_voice, speaker);
        false
    }

    fn is_playing_se(&mut self) -> u32 {
        slot::FREE
    }

    fn is_playing_se_secondary(&mut self) -> Option<u32> {
        None
    }

    fn stop_voice(&mut self) {}

    fn play_sound(&mut self, bank: i32, id: u16) {
        let _ = (bank, id);
    }
}

/// The sink a session without an audio owner uses.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct NoVoiceSink;
impl VoiceSink for NoVoiceSink {}

#[must_use]
pub fn dual_lane_answer(first: u32, second: u32) -> u32 {
    match (first, second) {
        (slot::LOADING, _) | (_, slot::LOADING) => slot::LOADING,
        (slot::FREE, slot::FREE) => slot::FREE,
        _ => slot::ALLOCATED,
    }
}

mod result {
    /// The handler positioned `+0x34` itself; do not advance.
    pub const KEEP_POINTER: u32 = 0x200;
    /// Free the `_MES_DATA` and its primitives.
    pub const FREE_SLOT: u32 = 0x800;
    /// Low byte 1: yield, `+0x28 -= 256`, stop for this frame.
    pub const WAIT_FRAME: u32 = 1;
    /// Low byte 2: stop this message.
    pub const TERMINATE: u32 = 2;
    /// 0xFF: PutText returns at once (USA2B8EF0..2B8EF4), the record
    /// already passed (2B8EC8..2B8EE8).
    pub const STOP: u32 = 0xFF;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PadInput {
    pub trigger: u16,
    pub held: u16,
}

impl PadInput {
    /// A single confirm press this frame.
    #[must_use]
    pub const fn press() -> Self {
        Self {
            trigger: PAD_CONFIRM,
            held: 0,
        }
    }
    #[must_use]
    pub const fn none() -> Self {
        Self {
            trigger: 0,
            held: 0,
        }
    }
    #[must_use]
    pub const fn confirm(self) -> bool {
        self.trigger & PAD_CONFIRM != 0
    }
    #[must_use]
    pub const fn confirm_held(self) -> bool {
        self.held & PAD_CONFIRM != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TalkConfig {
    pub build: lycoris_core::GameBuild,
    pub sync: f32,

    pub file_slot: i8,

    pub initial_style: PageStyle,
    /// `mes+0x18`/`+0x1A`, the origin every `04 20` is measured from.
    pub origin: [i32; 2],

    pub default_character: SpeakerEntry,

    pub suppress_obi: bool,

    pub raise_obi: bool,

    pub message_speed: u8,
}

impl Default for TalkConfig {
    fn default() -> Self {
        Self {
            build: lycoris_core::GameBuild::Usa,
            sync: 1.0,
            file_slot: 2,
            // USA CTalk::SetDefaultTextParam 2EB718..2EB7C4 (RmfStart 2EC4E0,
            // no message, not a balloon): colour 0x80A0A0A0, shadow 0, font
            // page 1, size 0x1000 x 0x1000 (2EB72C, 2EB784..2EB78C), origin
            // 0, 0; TextOut gets speed 0x800 (2EB730). Shipped dialogue sets
            // 0x0B33 x 0x1666 itself with a `03 20` record; the choices get
            // theirs from the balloon branch (2EB7D4..2EB834), not from here.
            initial_style: PageStyle {
                colour: 0x80A0_A0A0,
                dimensions: super::layout::Dimensions {
                    width: 0x1000,
                    height: 0x1000,
                },
                ..PageStyle::default()
            },
            origin: [0, 0],
            default_character: SpeakerEntry::default(),
            suppress_obi: false,
            raise_obi: false,
            message_speed: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ProperRequest {
    Character(u32),
    Number { value: i32, width: u8 },
    Item(u16),
}

/// Resolve the record's live event-value operand. Name kinds use +2's high
/// byte as the indirect flag; number kind always reads +4 as an event index.
pub fn proper_request(token: &Token<'_>, values: &[u32; 256]) -> Option<ProperRequest> {
    if token.dispatch() != Some(0x26) {
        return None;
    }
    let kind = token.byte(2)?;
    let high = token.byte(3)?;
    let operand = token.half(4)?;
    let indirect = || {
        values
            .get(usize::from(operand))
            .copied()
            .unwrap_or_default()
    };
    match kind {
        0 => Some(ProperRequest::Character(if high != 0 {
            indirect()
        } else {
            u32::from(operand)
        })),
        1 => Some(ProperRequest::Number {
            value: indirect() as i32,
            width: high,
        }),
        2 => Some(ProperRequest::Item(if high != 0 {
            indirect() as u16
        } else {
            operand
        })),
        _ => None,
    }
}

pub fn proper_number_words(
    font: &lycoris_formats::font::Font,
    value: i32,
    width: u8,
) -> Option<Vec<u16>> {
    let mut ascii = value.to_string();
    let width = usize::from(width);
    if width != 0 {
        if ascii.len() > width {
            ascii = ascii[ascii.len() - width..].to_owned();
        } else if ascii.len() < width {
            ascii = format!("{}{}", " ".repeat(width - ascii.len()), ascii);
        }
    }
    ascii
        .bytes()
        .map(|byte| {
            let sjis = match byte {
                b' ' => return Some(1),
                b'-' => 0x7C81,
                b'0'..=b'9' => 0x4F82 + (u16::from(byte - b'0') << 8),
                _ => return None,
            };
            font.glyph_for_shift_jis(sjis)
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BustupAction {
    Release,

    Create {
        parameter: u8,
    },
    /// Any other mode falls off the end of the switch and does nothing.
    None,
}

/// Everything the runtime hands other subsystems. Nothing here is applied by
/// this module; a session routes them to audio, characters and the overlay.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MessageEvent {
    RmfSpeakerInitialised {
        entry: SpeakerEntry,
    },

    WindowOpened {
        packet: usize,
        file_slot: i8,
    },

    WindowClosed,

    PageStarted {
        page: usize,
    },

    Signal {
        value: u16,
    },

    Speaker {
        selector: u16,
        speaker: Option<usize>,
        entry: Option<SpeakerEntry>,
        mode: u16,

        previous: Option<usize>,

        action: Option<BustupAction>,
    },

    PlaySound {
        channel: u8,
        id: u16,
        speaker: Option<usize>,
        /// Whether a voice attaches to the speaker's face (USA `_CbPlaySe`
        /// 2F14F8..2F1504): not when the speaker's `_CbSpeaker` mode
        /// (`+0x1DA`) carries bit 2.
        lip: bool,
    },

    Face {
        speaker: Option<usize>,
        kind: u8,
        value: u8,
    },

    Speak {
        speaker: Option<usize>,
        mouth_mode: u8,
    },

    /// USA `CTalk::Process` 2EB3D0: a character typed for an unvoiced
    /// speaker raises the speaker's face lip bit (`+0x2C8 |= 0x10`).
    SpeakerLip {
        speaker: usize,
    },

    SpeakingCycle {
        speaker: Option<usize>,
        low: u8,
        high: u8,
    },

    EyeNumber {
        speaker: Option<usize>,
        eye: u8,
    },

    EyeMove {
        speaker: Option<usize>,
        raw: u16,
    },

    Emotion {
        speaker: Option<usize>,
        raw: u16,
    },

    BustupVisibility {
        speaker: Option<usize>,
        mode: u8,
        action: BustupAction,
    },

    BustupLookup {
        speaker: Option<usize>,

        direction: bool,
    },

    BustupReleaseCount {
        speaker: Option<usize>,
        count: u16,
    },

    NameWindow(NameWindow),

    ProhibitSkip,
    /// A `0F 24` / `0F 62` selection the runtime stops on.
    SelectionRequested {
        offset: usize,
        dispatch: u8,
    },
    /// The answer [`TalkRuntime::select`] supplied.
    SelectionAnswered {
        offset: usize,
        choice: u16,
    },

    Jump {
        offset: usize,
    },

    ProperNoun {
        offset: usize,
    },

    MessageEnded,

    ObiWindow {
        message: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WindowState {
    /// `+0xB5 == -1`.
    Closed,
    /// `+0xB5 != -1`, `+0x28 == 0`.
    Running,

    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JumpRequest {
    pub offset: usize,
    pub condition: u8,
    pub operand: u64,
    pub target: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TalkRuntime {
    pub config: TalkConfig,

    file_slot: i8,
    packet_index: u16,
    text_slot: i32,
    end_flag: u8,
    signal: u16,
    wait_timer: f32,
    wait_flags: u8,
    cursor_frames: Option<f32>,
    voice_state: u8,
    skip_lock: u8,
    /// talk+0x10E bit 14: the Run's new-press Cross as CTalk::Process
    /// latched it (USA2EB310..2EB314). Refilled every Run; the text skip
    /// (2EB3C4..2EB3CC) and WaitCommandExit (2F1268..2F1270) clear it.
    #[serde(skip)]
    trigger_latch: bool,
    /// Window 0x19's result as message 5 published it for an ended talk
    /// (CTalk::Process USA2EB470..2EB48C). The world refills it every Run
    /// the talk has ended and the exit test takes it; without one the talk
    /// leaves as it does for an absent obi (-1).
    #[serde(skip)]
    exit_obi_result: Option<i32>,
    speaker_index: Option<usize>,
    speaker_entry: Option<SpeakerEntry>,
    speaker_mode: u16,
    /// `+0x1BA`: a character was typed for an unvoiced speaker.
    lip_request: bool,
    // --- _MES_DATA
    speed: u32,
    cost: u32,
    budget: i32,
    mes_flags: u8,
    cursor_token: usize,
    stream_live: bool,
    style: PageStyle,
    saved_style: Option<SavedTextState>,
    // --- reusable storage
    page_index: Option<usize>,
    page: LaidPage,
    revealed: usize,
    /// A glyph on this page was consumed without drawing (Voices bits 2/3).
    /// The window draws a prefix of the page, so nothing after it may be
    /// revealed, spaces included, or later spaces would expose it.
    hidden_glyph: bool,
    portraits: Vec<PortraitState>,
    name_window: Option<NameWindow>,
    /// The plate a Voice Only name command replaced, kept until the caller
    /// has looked for the speaker's bust-up.
    name_window_before: Option<NameWindow>,
    events: Vec<MessageEvent>,
    diagnostics: Vec<MessageDiagnostic>,
    pending_selection: Option<(usize, u8)>,
    selection_answer: Option<u16>,

    proper_words: std::collections::BTreeMap<usize, Vec<u16>>,
    /// RMF offsets whose kind-0 operand 9906 reads the speaker at callback time.
    proper_current_speaker: std::collections::BTreeSet<usize>,
    /// Live personal names keyed by resolved speaker-table character for this Run.
    proper_speaker_names: std::collections::BTreeMap<u16, Vec<u16>>,
    /// The scratch stream in progress, latched once at callback entry.
    proper_active: Option<(usize, usize, Vec<u16>)>,
    jump_defer: bool,
    pending_jump: Option<JumpRequest>,
    /// The world holds the shared random stream for this PutText and routes
    /// a bust-up Create (`_CbBupVisible` 2F2EE0, `_CbSpeaker`) as soon as its
    /// callback has run: CTalkBustup::Init creates the clone inside that
    /// callback (CreateCloneCharacter 2F03F0, flares drawn then), so a
    /// balloon draw after it in the same PutText comes after the clone's.
    #[serde(skip)]
    clone_yield: bool,
    /// Set by a Create callback while [`Self::clone_yield`] holds.
    #[serde(skip)]
    clone_request: bool,
    /// `Some(held)` while PutText waits for the world to route the Create;
    /// [`Self::continue_put_text`] resumes the record walk with `held`.
    #[serde(skip)]
    clone_yielded: Option<bool>,

    pub balloon: super::balloon::BalloonRuntime,

    balloon_input: Option<crate::message::WindowInput>,
    /// The Run's (new-press, repeat) pad words for a live choice, which
    /// `_CbWaitSelect` and `_CbWaitSelect2` read themselves. Refilled every
    /// Run and taken by the selection callback.
    #[serde(skip)]
    balloon_pad: (u16, u16),
    /// The values the selection callbacks stored to Radi+0x580 this Run
    /// (`_CbWaitSelect` USA2F2360 / 2F248C, `_CbWaitSelect2` 2F1E18 /
    /// 2F1FE4), in order. The world takes them right after the talk step.
    #[serde(skip)]
    stick_dpad_stores: Vec<u8>,
    /// `PlaybackPolicy::window_auto_confirm`, extended to the balloon.
    balloon_auto_confirm: Option<u32>,
    /// `PlaybackPolicy::balloon_auto_row`.
    balloon_auto_row: Option<u32>,

    balloon_options: Vec<LaidPage>,

    balloon_mirror: u8,

    camera_side: Vec<i8>,
    voice_playing: bool,
    frame: u64,
    /// World policy and tick at this callback's semantic boundary.
    strict_accuracy: bool,
    accuracy_tick: u64,
    /// `gpCTMessage`'s message slots and glyph cells. Only the talk's own
    /// messages are counted here so far.
    #[serde(default)]
    pub text_pool: TextPool,
    /// talk+0x130..+0x13C, the option messages' slots; `Some` while +0x140
    /// holds `CreateBalloonMessage`'s buffer (2F0DB0 .. 2F0D28).
    #[serde(default)]
    balloon_slots: Option<Vec<i32>>,
    /// `(packet, first page, last page)` the running message has read since
    /// its TextOut: one page, or more when `_CbSentence` found no slot.
    #[serde(default)]
    page_span: Option<(usize, usize, usize)>,
    /// Draw indices of the running message's glyphs that found no cell.
    #[serde(default)]
    page_dropped: std::collections::BTreeSet<usize>,
    /// The Proper words the running message was laid with, so laying it
    /// again after a drop places the same glyphs.
    #[serde(default)]
    page_proper: std::collections::BTreeMap<usize, Vec<u16>>,
}

impl Default for TalkRuntime {
    fn default() -> Self {
        Self::new(TalkConfig::default())
    }
}

impl TalkRuntime {
    pub fn set_accuracy_boundary(&mut self, strict: bool, tick: u64) {
        self.strict_accuracy = strict;
        self.accuracy_tick = tick;
    }

    pub fn set_observed_message_speed(&mut self, speed: u8) {
        // Native callbacks read the persistent setting on every visit.
        self.config.message_speed = speed & 3;
    }

    #[must_use]
    pub fn new(config: TalkConfig) -> Self {
        Self {
            config,
            file_slot: -1,
            packet_index: 0,
            text_slot: -1,
            end_flag: 0,
            signal: 0,
            wait_timer: 0.0,
            wait_flags: 0,
            cursor_frames: None,
            voice_state: 0,
            skip_lock: 0,
            trigger_latch: false,
            exit_obi_result: None,
            speaker_index: None,
            speaker_entry: None,
            speaker_mode: 0,
            lip_request: false,
            speed: config.initial_style.speed,
            cost: config.initial_style.speed,
            budget: 0,
            mes_flags: 0,
            cursor_token: 0,
            stream_live: false,
            style: config.initial_style,
            saved_style: None,
            page_index: None,
            page: LaidPage::default(),
            revealed: 0,
            hidden_glyph: false,
            portraits: Vec::new(),
            name_window: None,
            name_window_before: None,
            events: Vec::new(),
            diagnostics: Vec::new(),
            pending_selection: None,
            selection_answer: None,
            proper_words: std::collections::BTreeMap::new(),
            proper_current_speaker: std::collections::BTreeSet::new(),
            proper_speaker_names: std::collections::BTreeMap::new(),
            proper_active: None,
            jump_defer: false,
            pending_jump: None,
            clone_yield: false,
            clone_request: false,
            clone_yielded: None,
            balloon: super::balloon::BalloonRuntime::new(),
            balloon_input: None,
            balloon_pad: (0, 0),
            stick_dpad_stores: Vec::new(),
            balloon_auto_confirm: None,
            balloon_auto_row: None,
            balloon_mirror: 0,
            balloon_options: Vec::new(),
            camera_side: Vec::new(),
            voice_playing: false,
            frame: 0,
            strict_accuracy: false,
            accuracy_tick: 0,
            text_pool: TextPool::new(),
            balloon_slots: None,
            page_span: None,
            page_dropped: std::collections::BTreeSet::new(),
            page_proper: std::collections::BTreeMap::new(),
        }
    }

    /// Replace this Run's live Proper sources. An active scratch expansion
    /// remains latched as native +0xC8 does until its final glyph is consumed.
    pub fn clear_proper_words(&mut self) {
        self.proper_words.clear();
        self.proper_current_speaker.clear();
        self.proper_speaker_names.clear();
    }

    pub fn set_proper_current_speaker(&mut self, offset: usize) {
        self.proper_current_speaker.insert(offset);
    }

    pub fn set_proper_speaker_name(&mut self, character: u16, words: Vec<u16>) {
        self.proper_speaker_names.insert(character, words);
    }

    #[must_use]
    pub fn current_speaker_entry(&self) -> Option<SpeakerEntry> {
        self.speaker_entry
    }
    #[must_use]
    pub fn cursor_token_index(&self) -> usize {
        self.cursor_token
    }

    fn callback_proper_words(&self, offset: usize) -> Option<Vec<u16>> {
        if self.proper_current_speaker.contains(&offset) {
            let speaker = self.speaker_entry?;
            self.proper_speaker_names.get(&speaker.character).cloned()
        } else {
            self.proper_words.get(&offset).cloned()
        }
    }

    pub fn set_proper_words(&mut self, offset: usize, words: Vec<u16>) {
        self.proper_words.insert(offset, words);
    }

    /// Heap retained by in-progress Proper words and callback speaker names.
    #[must_use]
    pub fn retained_proper_bytes(&self) -> usize {
        self.proper_words
            .iter()
            .map(|(_, words)| std::mem::size_of::<(usize, Vec<u16>)>() + words.capacity() * 2)
            .sum::<usize>()
            + self.proper_current_speaker.len() * std::mem::size_of::<usize>()
            + self
                .proper_speaker_names
                .iter()
                .map(|(_, words)| std::mem::size_of::<(u16, Vec<u16>)>() + words.capacity() * 2)
                .sum::<usize>()
            + self
                .proper_active
                .as_ref()
                .map_or(0, |(_, _, words)| words.capacity() * 2)
    }

    /// Allow the session to evaluate a Jump after the record walk yields,
    /// with the same WorldHost and interpreter used by script conditions.
    pub fn set_jump_defer(&mut self, enabled: bool) {
        self.jump_defer = enabled;
    }

    #[must_use]
    pub fn take_pending_jump(&mut self) -> Option<JumpRequest> {
        self.pending_jump.take()
    }

    pub fn set_jump_cursor(&mut self, token_index: usize) {
        self.cursor_token = token_index;
        self.proper_active = None;
    }

    pub fn resume_after_jump(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        self.put_text(packet, metrics, false, voice)
    }

    /// Let PutText stop right after a bust-up Create callback so the world
    /// can make the clone before the next callback runs. The world enables
    /// it only around its own PutText calls.
    pub fn set_clone_yield(&mut self, enabled: bool) {
        self.clone_yield = enabled;
        if !enabled {
            self.clone_request = false;
        }
    }

    /// PutText stopped after a bust-up Create and waits for
    /// [`Self::continue_put_text`].
    #[must_use]
    pub fn clone_yielded(&self) -> bool {
        self.clone_yielded.is_some()
    }

    /// The rest of the PutText a bust-up Create stopped: the record walk goes
    /// on from the next record with the same budget, as the console's loop
    /// does after the callback returns.
    pub fn continue_put_text(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        let Some(held) = self.clone_yielded.take() else {
            return Ok(());
        };
        if !(self.window_open() && self.stream_live) {
            return Ok(());
        }
        self.put_text_loop(packet, metrics, held, voice)
    }

    fn request_clone_yield(&mut self) {
        if self.clone_yield {
            self.clone_request = true;
        }
    }

    pub fn set_camera_side(&mut self, table: Vec<i8>) {
        self.camera_side = table;
    }

    #[must_use]
    pub fn camera_side(&self, index: usize) -> Option<i8> {
        self.camera_side.get(index).copied()
    }

    /// The whole table, for the report.
    #[must_use]
    pub fn camera_side_table(&self) -> &[i8] {
        &self.camera_side
    }

    pub fn seed_release_counts(&mut self, settled: &dyn Fn(usize) -> bool) {
        for index in 0..self.portraits.len() {
            if let Some(state) = self.portraits.get_mut(index) {
                state.release_count = if settled(index) {
                    crate::message::bustup::RELEASE_COUNT_NEVER
                } else {
                    crate::message::bustup::RELEASE_COUNT_DEFAULT
                };
            }
        }
    }

    #[must_use]
    pub fn portrait_count(&self) -> usize {
        self.portraits.len()
    }

    pub fn start(&mut self, packet: &MessagePacket<'_>) -> bool {
        if self.window_open() {
            return false;
        }
        self.reset_storage();
        self.packet_index = u16::try_from(packet.index).unwrap_or(u16::MAX);
        if packet.empty() {
            return false;
        }
        if !packet.starts_with_sentence() {
            self.diagnostics
                .push(MessageDiagnostic::PacketDoesNotOpenWithSentence {
                    code: "message.packet.not_a_sentence",
                    packet: packet.index,
                });
        }
        self.portraits
            .extend((0..packet.speakers.len()).map(|speaker| PortraitState {
                speaker,
                ..PortraitState::default()
            }));
        self.file_slot = self.config.file_slot;
        self.end_flag = 0;
        self.cursor_token = 0;
        self.style = self.config.initial_style;
        // RmfStart USA2EC4D8..2EC514: SetDefaultTextParam(0, false) fills
        // the template and TextOut takes the first message's slot (+0x24).
        // With no slot RmfStart answers 0 with +0xB5 already set (2EC4A4):
        // the talk stays open with nothing to run, no character sub-manager
        // and no obi raise (2EC518..2EC590 are skipped).
        self.text_slot = self.text_pool.text_out(TALK_TEXT_ID);
        if self.text_slot < 0 {
            self.stream_live = false;
            return false;
        }
        self.stream_live = true;

        self.speed = self.style.speed & TEXT_OUT_SPEED_MASK;
        self.cost = self.speed;
        self.budget = i32::try_from(self.speed).unwrap_or(i32::MAX);
        self.events.push(MessageEvent::WindowOpened {
            packet: packet.index,
            file_slot: self.file_slot,
        });

        if self.config.raise_obi {
            for message in [5u16, 1, 0x0B] {
                self.events.push(MessageEvent::ObiWindow { message });
            }
        }
        true
    }

    fn reset_storage(&mut self) {
        self.saved_style = None;
        self.portraits.clear();
        self.camera_side.clear();
        self.events.clear();
        self.diagnostics.clear();
        self.page.lines.clear();
        self.page = LaidPage::default();
        self.name_window = None;
        self.name_window_before = None;
        self.pending_selection = None;
        self.selection_answer = None;
        self.proper_words.clear();
        self.proper_current_speaker.clear();
        self.proper_speaker_names.clear();
        self.proper_active = None;
        self.pending_jump = None;
        self.balloon.reset();
        self.balloon_options.clear();
        self.balloon_slots = None;
        self.page_span = None;
        self.page_dropped.clear();
        self.page_proper.clear();
        self.page_index = None;
        self.revealed = 0;
        self.hidden_glyph = false;
        self.signal = 0;
        self.wait_timer = 0.0;
        self.wait_flags = 0;
        self.cursor_frames = None;
        self.voice_state = 0;
        self.skip_lock = 0;
        self.speaker_index = None;
        self.speaker_entry = None;
        self.speaker_mode = 0;
        self.mes_flags = 0;
        self.frame = 0;
        self.file_slot = -1;
        self.text_slot = -1;
    }

    // ------------------------------------------------------------- queries --

    #[must_use]
    pub fn window_state(&self) -> WindowState {
        match (self.file_slot, self.end_flag) {
            (-1, _) => WindowState::Closed,
            (_, 0) => WindowState::Running,
            _ => WindowState::Ended,
        }
    }
    #[must_use]
    pub fn window_open(&self) -> bool {
        self.file_slot != -1
    }
    #[must_use]
    pub fn waiting(&self) -> bool {
        self.wait_timer != 0.0
    }
    #[must_use]
    pub fn signal(&self) -> u16 {
        self.signal
    }
    #[must_use]
    pub fn revealed(&self) -> usize {
        self.revealed
    }
    #[must_use]
    pub fn page_index(&self) -> Option<usize> {
        self.page_index
    }
    /// The live page's layout, valid while a page is open.
    #[must_use]
    pub fn page(&self) -> Option<&LaidPage> {
        self.page_index.map(|_| &self.page)
    }
    #[must_use]
    pub fn events(&self) -> &[MessageEvent] {
        &self.events
    }
    #[must_use]
    pub fn diagnostics(&self) -> &[MessageDiagnostic] {
        &self.diagnostics
    }
    /// A selection record the stream stopped on: `(packet byte offset,
    /// dispatch index)`.
    #[must_use]
    pub fn pending_selection(&self) -> Option<(usize, u8)> {
        self.pending_selection
    }

    /// Queue this Run's selection button and the policy that stands in for a
    /// player. The world calls it once per Run, before the message phase.
    pub fn set_balloon_input(
        &mut self,
        input: Option<crate::message::WindowInput>,
        auto_confirm: Option<u32>,
    ) {
        self.balloon_input = input;
        self.balloon_auto_confirm = auto_confirm;
    }
    /// This Run's real (new-press, repeat) words for a live choice:
    /// `_CbWaitSelect` (USA2F23C4..2F23CC, 2F2420) and `_CbWaitSelect2`
    /// (2F1E90, 2F1EFC, 2F1F40) move from Radi+0x54C and test Circle and
    /// Cross on the new-press latch in the same call.
    pub fn set_balloon_pad(&mut self, pressed: u16, repeated: u16) {
        self.balloon_pad = (pressed, repeated);
    }
    /// The Radi+0x580 stores the selection callbacks made since the last
    /// call: 1 on every Run a choice waits, 0 when it closes.
    pub fn take_stick_dpad_stores(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.stick_dpad_stores)
    }
    /// `PlaybackPolicy::balloon_auto_row`, the row the policy's confirm lands
    /// on.
    pub fn set_balloon_auto_row(&mut self, row: Option<u32>) {
        self.balloon_auto_row = row;
    }

    pub fn set_balloon_mirror(&mut self, mirror: u8) {
        self.balloon_mirror = mirror;
    }
    /// Each live option laid out, in option order.
    #[must_use]
    pub fn balloon_options(&self) -> &[LaidPage] {
        &self.balloon_options
    }
    /// A live choice is past its open animation and reading the edge word, so
    /// a queued button would be consumed this Run.
    #[must_use]
    pub fn balloon_accepting_input(&self) -> bool {
        self.balloon.accepting_input()
    }

    #[must_use]
    pub const fn selection_result(&self) -> i32 {
        self.balloon.answer()
    }

    #[must_use]
    pub fn selection_elapsed(&self) -> i32 {
        self.balloon.answer_elapsed()
    }

    #[must_use]
    pub fn waits_forever(&self) -> bool {
        self.wait_timer == NEVER
    }

    pub fn set_voice_playing(&mut self, playing: bool) {
        self.voice_playing = playing;
    }

    /// CTalk::Process USA2EB470..2EB48C: with +0x28 == 1 window 0x19 gets
    /// message 5 and the result it published (Radi+0x164 -> +0x458, the obi's
    /// state byte, or -1 without the process) decides this Run's RmfExit.
    pub fn set_exit_obi_result(&mut self, result: i32) {
        self.exit_obi_result = Some(result);
    }

    #[must_use]
    pub fn voice_state(&self) -> u8 {
        self.voice_state
    }
    /// Answer a pending selection and continue past its record.
    pub fn select(&mut self, choice: u16) {
        let Some((offset, _)) = self.pending_selection.take() else {
            return;
        };
        self.selection_answer = Some(choice);
        self.cursor_token += 1;
        self.events
            .push(MessageEvent::SelectionAnswered { offset, choice });
    }
    /// Drain the events raised so far, keeping the allocation.
    pub fn take_events(&mut self, out: &mut Vec<MessageEvent>) {
        out.append(&mut self.events);
    }

    pub fn clear_name_window(&mut self) {
        self.name_window = None;
    }

    /// USA _CbNameWindow 2F2920: Voice Only with no bust-up for the speaker
    /// returns before any window message, so the earlier plate stays.
    pub fn refuse_flipped_name_window(&mut self) -> Option<NameWindow> {
        self.name_window = self.name_window_before.take();
        self.name_window
    }

    /// The tick publication.
    #[must_use]
    pub fn snapshot(&self, tick: u64) -> MessageSnapshot {
        MessageSnapshot {
            tick,
            file_slot: self.file_slot,
            packet: self.packet_index,
            text_slot: self.text_slot,
            text_pool_words: self.text_pool.digest_words(),
            page: self.page_index,
            revealed: self.revealed,
            total: self.page.drawn,
            signal: self.signal,
            wait_remaining: self.wait_timer,
            wait_flags: self.wait_flags,
            skip_lock: self.skip_lock,
            waiting: self.waiting(),
            cursor: self.cursor_frames,
            speaker: self.speaker_index.zip(self.speaker_entry),
            style: self.style,
            portraits: self.portraits.clone(),
            camera_side: self.camera_side.clone(),
            name_window: self.name_window,
            box_extent: self.page.extent,
            ended: self.end_flag == 1,

            obi: crate::message::ObiState::default(),

            windows: crate::message::window::WindowsSnapshot::default(),

            balloon: self.balloon.publish(),
            balloon_options: self.balloon_options.clone(),
            // `gpTalkBustup` is a separate global; the world overwrites this
            // for the same reason it overwrites `obi`.
            bustup: crate::message::bustup::BustupSnapshot::default(),
        }
    }

    // ---------------------------------------------------------------- tick --

    /// One engine Run's message phase, with no audio owner.
    pub fn step(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        input: PadInput,
    ) -> io::Result<()> {
        self.step_with(packet, metrics, input, &mut NoVoiceSink)
    }

    pub fn step_with(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        input: PadInput,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        if self.process(input, voice) {
            self.put_text_step(packet, metrics, input, voice)?;
        }
        Ok(())
    }

    /// The `CTalk::Process` half of a frame (USA 2EB2F0..2EB4BC): the pad
    /// latch, the text skip, the lip request and, for an ended talk, the
    /// exit. `CRadiSceneAfter::Run` calls it after the window list
    /// (2C4D80) and before the bust-ups (2C4D98). Answers whether the
    /// `PutText` half has anything to run this frame.
    pub fn process(&mut self, input: PadInput, voice: &mut dyn VoiceSink) -> bool {
        self.frame += 1;
        // `RefreshCache` is not the talk's: CRadiSceneAfter::Run calls it
        // last (USA2C4F20), after every window and the talk ran and PutText
        // ran for slots 1..0xFF (2C4DC8..2C4DF4); the world calls
        // `TextPool::refresh_cache` at the end of its message phase.
        // CTalk::Process USA2EB310..2EB314: the new-press word is latched
        // once per frame and stays for every callback of that frame.
        self.trigger_latch = input.confirm();

        if self.window_open() {
            self.speaker_lip();
            match self.end_flag {
                0 => {
                    if self.trigger_latch && self.skip_lock == 0 {
                        self.mes_flags |= 1;
                        self.skip_lock |= 8;
                        // USA2EB3C4..2EB3CC: the skip takes Cross.
                        self.trigger_latch = false;
                    }
                }
                _ => {
                    // CTalk::Process USA2EB490..2EB4A8: RmfExit runs when the
                    // published result is negative or has bit 1 clear; a
                    // moving obi (2 lowering, 3 raising) keeps the talk.
                    let result = self.exit_obi_result.take();
                    if result.is_none_or(|result| result < 0 || result & 2 == 0) {
                        self.rmf_exit(voice);
                    }
                    return false;
                }
            }
        }
        self.exit_obi_result = None;
        true
    }

    /// The `PutText` half of a frame: the talk's message slot runs its
    /// stream and the callbacks (`CRadiSceneAfter::Run` USA2C4DC8..2C4DF4,
    /// after the bust-ups' Process at 2C4D98). A window or bust-up message a
    /// callback sends is first acted on by that owner's next frame.
    pub fn put_text_step(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        input: PadInput,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        if self.window_open() && self.stream_live {
            self.put_text(packet, metrics, input.confirm_held(), voice)?;
        }
        Ok(())
    }

    /// USA `CTalk::Process` 2EB3D0..2EB460: consume `+0x1BA` for the
    /// current speaker unless its `_CbSpeaker` mode carries bit 2.
    fn speaker_lip(&mut self) {
        if std::mem::take(&mut self.lip_request)
            && let Some(speaker) = self.speaker_index
            && self.speaker_mode & 4 == 0
        {
            self.events.push(MessageEvent::SpeakerLip { speaker });
        }
    }

    /// USA `CTalk::TextCallBackCharacter` 2F1350, its lip tail 2F13E0: no
    /// request while a balloon is live (`+0x140`), for a voiced page
    /// (`+0x2B`), or for codes below 0x49 on a nonzero font page with no
    /// high bits (PutText 2B92B0 packs page<<16 | (hi&0xC0)<<8 | code).
    fn character_lip(&mut self, word: u16) {
        if self.balloon.is_live() || self.speaker_index.is_none() || self.voice_state != 0 {
            return;
        }
        let [low, high] = word.to_le_bytes();
        let code = u16::from(low.wrapping_sub(0x10)) + u16::from(high & 0x3F) * 0xF0;
        if self.style.font_page != 0 && high & 0xC0 == 0 && code < 0x49 {
            return;
        }
        self.lip_request = true;
    }

    pub(crate) fn rmf_exit(&mut self, voice: &mut dyn VoiceSink) {
        // USA2EBE3C: an already closed CTalk (+B5 == -1) owns nothing.
        // In particular, time-change cleanup must not lower an event's obi.
        if !self.window_open() {
            return;
        }
        // USA2EBE50: ReleaseBalloonMessage drops a live choice (+0x140 = 0).
        self.release_balloon_messages();
        self.balloon.reset();
        self.balloon_options.clear();
        self.pending_selection = None;
        // USA2EBE60: _CbEnd itself (with no message: WipeMessage), which
        // acts only when the stream never reached its end (+0x28 == 0).
        self.end_message_with(false);
        voice.stop_voice();
        self.file_slot = -1;
        self.text_slot = -1;
        self.end_flag = 0;
        self.stream_live = false;
        // USA2EBE68..2EBEB0: window 0x19 gets 5, 1, 0xC again unless +0x29.
        if !self.config.suppress_obi {
            self.events.push(MessageEvent::ObiWindow { message: 0x0C });
        }
        self.events.push(MessageEvent::WindowClosed);
    }

    fn put_text(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        held: bool,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        self.clone_yielded = None;
        if self.mes_flags & 2 != 0 {
            self.mes_flags &= !2;
            return Ok(());
        }
        if self.mes_flags & 1 != 0 {
            self.budget = i32::try_from(self.speed)
                .unwrap_or(i32::MAX)
                .saturating_mul(FAST_FORWARD_CHARS);
        } else {
            let step = (FRAME_BUDGET as f32 * self.config.sync) as i32;
            self.budget = self.budget.saturating_add(step);
        }
        self.cost = self.speed;
        self.put_text_loop(packet, metrics, held, voice)
    }

    /// PutText's record walk (`jalr` 2B8EB0 / 2B92F8 per record).
    fn put_text_loop(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        held: bool,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<()> {
        self.clone_request = false;
        loop {
            if self.mes_flags & 4 == 0 && self.budget < i32::try_from(self.cost).unwrap_or(i32::MAX)
            {
                return Ok(());
            }
            self.cost = self.speed;
            let Some(token) = packet.tokens.get(self.cursor_token).copied() else {
                self.end_message();
                return Ok(());
            };
            // The latch outlives this token: only the text skip and
            // WaitCommandExit clear talk+0x10E.
            let (result, spent) = self.dispatch(packet, metrics, &token, held, voice)?;
            if result & result::KEEP_POINTER == 0 {
                self.cursor_token += 1;
            }
            if spent {
                self.budget = self
                    .budget
                    .saturating_sub(i32::try_from(self.cost).unwrap_or(i32::MAX));
            }
            match result & 0xFF {
                result::TERMINATE | result::STOP => return Ok(()),
                result::WAIT_FRAME => {
                    self.budget = self.budget.saturating_sub(FRAME_BUDGET);
                    return Ok(());
                }
                _ => {}
            }
            if self.pending_selection.is_some() {
                return Ok(());
            }
            if std::mem::take(&mut self.clone_request) {
                self.clone_yielded = Some(held);
                return Ok(());
            }
        }
    }

    fn character_callback_consumes_without_drawing(&self) -> bool {
        match self.config.message_speed {
            3 => true,
            2 => self.voice_state != 0,
            _ => false,
        }
    }

    fn selection(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        token: &Token<'_>,
        dispatch: u8,
    ) -> io::Result<u32> {
        use super::balloon::{BalloonKind, BalloonStep};
        let kind = if dispatch == 0x22 {
            BalloonKind::Cursor
        } else {
            BalloonKind::Balloon
        };
        let after = token.offset + token.raw.len();
        if !self.balloon.is_live() {
            // Selection-option Proper 9906 reads the speaker after all prior
            // callbacks, not the speaker from this Run's source prewalk.
            for offset in &self.proper_current_speaker {
                if let Some(speaker) = self.speaker_entry
                    && let Some(words) = self.proper_speaker_names.get(&speaker.character)
                {
                    self.proper_words.insert(*offset, words.clone());
                }
            }

            let timeout = token.half(2).unwrap_or(0);
            let raw = token.byte(4).unwrap_or(0);
            if self.strict_accuracy {
                let (ranges, _) = super::balloon::read_options(
                    packet.raw,
                    after,
                    usize::from(raw & super::balloon::COUNT_MASK),
                );
                if let Some(offset) = ranges.into_iter().find_map(|range| {
                    (super::balloon::copy_option_with_proper(
                        packet.raw,
                        &range,
                        &self.proper_words,
                    )
                    .proper_nouns
                        != 0)
                        .then_some(range.start)
                }) {
                    let mut fault = crate::accuracy::UnsupportedBehavior::new(
                        "WG04",
                        format!(
                            "selection-option Proper source at RMF byte {offset} is unavailable"
                        ),
                        self.accuracy_tick,
                    );
                    fault.opcode = Some(0x89);
                    return Err(fault.into_error());
                }
            }

            let points = if kind == BalloonKind::Cursor {
                (0..usize::from(raw & super::balloon::COUNT_MASK))
                    .map(|index| {
                        let at = 6 + index * 4;
                        [
                            token.signed_half(at).unwrap_or(0),
                            token.signed_half(at + 2).unwrap_or(0),
                        ]
                    })
                    .collect()
            } else {
                Vec::new()
            };
            self.balloon.open(
                kind,
                self.frame,
                token.offset,
                timeout,
                raw,
                points,
                packet.raw,
                after,
                self.balloon_mirror,
            );
            self.lay_balloon_options(packet, metrics);
            // WaitCommandInit USA2F1288 (called at 2F234C and 2F1DF8) locks
            // the text skip, so Process leaves Cross in the latch for the
            // choice.
            self.skip_lock |= 2;
            self.pending_selection = Some((token.offset, dispatch));
            self.events.push(MessageEvent::SelectionRequested {
                offset: token.offset,
                dispatch,
            });
        }
        // _CbWaitSelect USA2F2358..2F2360 and _CbWaitSelect2 2F1E10..2F1E18
        // write Radi+0x580 = 1 on every call, the opening one included, so
        // ReadPad folds the left stick into the repeat word the cursor reads.
        self.stick_dpad_stores.push(1);
        let input = self.balloon_input.take();
        let pad = std::mem::take(&mut self.balloon_pad);
        let sync = self.config.sync;
        let auto = self.balloon_auto_confirm;
        let row = self.balloon_auto_row;
        let step = self.balloon.run_with_pad(sync, input, pad, auto, row);
        Ok(match step {
            None | Some(BalloonStep::Waiting) => result::KEEP_POINTER | result::WAIT_FRAME,
            Some(BalloonStep::Closed {
                answer,
                skip_halfwords,
                ..
            }) => {
                // WaitCommandExit USA2F1250 and 2F1268..2F1270 (called at
                // 2F247C and 2F1FC4): the lock and the latch are released.
                self.skip_lock &= !2;
                self.trigger_latch = false;
                // 2F248C / 2F1FE4: the exit clears Radi+0x580, with no saved
                // copy to write back.
                self.stick_dpad_stores.push(0);
                self.pending_selection = None;
                // _CbWaitSelect2 USA2F1FD8: ReleaseBalloonMessage.
                self.release_balloon_messages();
                self.balloon_options.clear();
                let choice = u16::try_from(answer.max(0)).unwrap_or(u16::MAX);
                self.selection_answer = Some(choice);
                self.events.push(MessageEvent::SelectionAnswered {
                    offset: token.offset,
                    choice,
                });
                let resume = after + 2 * skip_halfwords as usize;
                match packet
                    .tokens
                    .iter()
                    .position(|other| other.offset >= resume)
                {
                    Some(index) => {
                        self.cursor_token = index;
                        result::KEEP_POINTER
                    }
                    None => {
                        // The stream this port holds ends inside the options,
                        // because `walk_tokens` stopped at the first
                        // terminator. The console resumes past the last one;
                        // here there is nothing left to run.
                        self.diagnostics
                            .push(MessageDiagnostic::RecordUnsimulated {
                                code: "message.selection.stream_ends_in_the_options",
                                callback: callback_name(dispatch),
                                dispatch,
                                offset: token.offset,
                                note: "message state+0x34 += 2 * dialogue runtime+0x144 lands past this packet's walked tokens, so the message ends here",
                            });
                        self.end_message();
                        result::TERMINATE
                    }
                }
            }
        })
    }

    fn lay_balloon_options(&mut self, packet: &MessagePacket<'_>, metrics: &dyn GlyphMetrics) {
        use super::balloon::{
            SELECTED_TEXT_COLOUR, TEXT_ANCHOR, TEXT_BOX, UNSELECTED_TEXT_COLOUR,
            copy_option_with_proper, option_text_height,
        };
        self.balloon_options.clear();
        let Some(live) = self.balloon.live() else {
            return;
        };
        let count = live.count();
        let mirror = live.mirror;
        let creates_messages = live.kind == super::balloon::BalloonKind::Balloon;
        let ranges: Vec<(std::ops::Range<usize>, [i16; 2])> = live
            .frames
            .iter()
            .map(|frame| (frame.text.clone(), frame.anchor))
            .collect();
        if creates_messages {
            // CreateBalloonMessage USA2F0D9C..2F0DB0: ReleaseBalloonMessage,
            // then the +0x140 buffer.
            self.release_balloon_messages();
            self.balloon_slots = Some(Vec::new());
        }

        let line_height = i32::from(self.style.dimensions.height) / 128;
        for (index, (range, anchor)) in ranges.into_iter().enumerate() {
            if creates_messages {
                // 2F0F78..2F0F80: TextOut for each option, its slot at
                // talk+0x130 + 4 * option (-1 when there is none).
                let slot = self.text_pool.text_out(TALK_TEXT_ID);
                if let Some(slots) = self.balloon_slots.as_mut() {
                    slots.push(slot);
                }
                if slot < 0 {
                    // No message, so nothing of this option is drawn.
                    self.balloon_options.push(LaidPage::default());
                    continue;
                }
            }
            if range.is_empty() {
                continue;
            }

            let copied = copy_option_with_proper(packet.raw, &range, &self.proper_words);
            if copied.proper_nouns != 0 {
                self.diagnostics.push(MessageDiagnostic::RecordUnsimulated {
                    code: "message.balloon.proper_source_unavailable",
                    callback: "CreateBalloonMessage",
                    dispatch: 0x26,
                    offset: range.start,
                    note: "the option carries an unresolved 0F x6 record; set proper needs a source name before it can emit glyphs",
                });
            }
            let Ok(tokens) = super::tokens::walk_tokens(&copied.bytes, 0, BALLOON_TOKEN_LIMIT)
            else {
                continue;
            };

            let colour = if index == 0 {
                SELECTED_TEXT_COLOUR
            } else {
                UNSELECTED_TEXT_COLOUR
            };
            if self.config.build == lycoris_core::GameBuild::Japan {
                let mut style = self.config.initial_style;
                style.colour = colour;
                style.dimensions = super::layout::Dimensions {
                    width: 0x0C00,
                    height: 0x0C00,
                };
                let probe = super::layout::layout_page(&tokens, style, [0, 0], metrics);
                let dropped = self.option_glyph_cells(&probe, creates_messages);
                let mut page = if dropped.is_empty() {
                    probe
                } else {
                    super::layout::layout_page_dropping(&tokens, style, [0, 0], metrics, &dropped)
                };
                let line_count = page.lines.len() as i32;
                for (row, line) in page.lines.iter_mut().enumerate() {
                    let glyphs = line
                        .glyphs
                        .iter()
                        .filter(|glyph| glyph.kind == super::layout::DrawKind::Glyph)
                        .count() as i32;
                    let x = i32::from(anchor[0]) + 128 - glyphs * 12;
                    let y = i32::from(anchor[1]) + 81 - (line_count - 1) * 12 + row as i32 * 24;
                    let delta = [x - line.x, y - line.y];
                    line.x = x;
                    line.y = y;
                    for glyph in &mut line.glyphs {
                        glyph.x += delta[0];
                        glyph.y += delta[1];
                    }
                }
                page.extent[1] = line_count * 24;
                self.balloon_options.push(page);
                continue;
            }
            // SetDefaultTextParam's balloon branch USA2EB7C8..2EB86C (called
            // at 2F0F3C with the running message): shadow 0, size 0x0B33 x
            // 0x1666 whatever the dialogue uses, font page (+0x0C) from the
            // running message, speed 0; the colour follows at 2F0F44..2F0F70.
            let style = PageStyle {
                colour,
                shadow: 0,
                dimensions: super::layout::Dimensions::DIALOGUE_2005,
                speed: 0,
                font_page: self.style.font_page,
            };
            // Speed 0: TextOut runs PutText at once (2B9BC8..2B9BEC), so
            // every glyph meets the cells before the option is placed.
            let probe = super::layout::layout_page(&tokens, style, [0, 0], metrics);
            let dropped = self.option_glyph_cells(&probe, creates_messages);
            let measured = if dropped.is_empty() {
                probe
            } else {
                super::layout::layout_page_dropping(&tokens, style, [0, 0], metrics, &dropped)
            };

            let height = option_text_height(&measured, 0);
            let origin = [
                i32::from(anchor[0]) + ((TEXT_BOX[0] - measured.extent[0]) >> 1),
                i32::from(anchor[1]) + ((TEXT_BOX[1] - height) >> 1) + line_height,
            ];
            self.balloon_options
                .push(super::layout::layout_page_dropping(
                    &tokens, style, origin, metrics, &dropped,
                ));
        }
        let _ = (count, mirror, TEXT_ANCHOR);
    }

    /// USA `CTalk::_CbEnd` 2F3110. It does nothing but answer its result
    /// while a choice is live (+0x140, 2F312C) or once it has run (+0x28,
    /// 2F313C). Otherwise window 0x19 gets 5, 1, 0xC unless +0x29
    /// (2F3148..2F3190), the text goes, window 6 gets 0xC (2F31E4) and
    /// +0x28 = 1 (2F31FC).
    fn end_message(&mut self) {
        self.end_message_with(true);
    }

    /// [`Self::end_message`] with (`true`, from PutText) or without
    /// (`false`, `RmfExit`'s `_CbEnd(this, 0, 0)`) the running message.
    fn end_message_with(&mut self, message: bool) {
        if self.balloon.is_live() || self.end_flag == 1 {
            return;
        }
        self.stream_live = false;
        self.end_flag = 1;
        if !self.config.suppress_obi {
            self.events.push(MessageEvent::ObiWindow { message: 0x0C });
        }
        // 2F3198..2F31DC: the message, its text cache and its sprites are
        // released here, so no page is left to draw while the talk waits
        // for RmfExit. With the message: ClearTextCache(1) (2F31A4), +0x24 =
        // -1 (2F31B0) and result 0x800, with which PutText frees the slot
        // it runs (2B98A0..2B9908). Without one: WipeMessage (2F31C8).
        if message {
            self.text_pool.clear_text_cache(i32::from(TALK_TEXT_ID));
            if self.text_slot > 0 {
                self.text_pool.clear(self.text_slot);
            }
            self.text_slot = -1;
        } else {
            self.wipe_message();
        }
        self.page_index = None;
        self.page_span = None;
        self.page_dropped.clear();
        self.events.push(MessageEvent::MessageEnded);
    }

    /// `CTalk::WipeMessage` USA2EB130: with +0x24 a slot, Clear(+0x24)
    /// (2EB150), ClearTextCache(1) (2EB160) and +0x24 = -1 (2EB16C).
    fn wipe_message(&mut self) {
        if self.text_slot != -1 {
            self.text_pool.clear(self.text_slot);
            self.text_pool.clear_text_cache(i32::from(TALK_TEXT_ID));
            self.text_slot = -1;
        }
    }

    /// `CTalk::ReleaseBalloonMessage` USA2F0CA0: with +0x140 set (2F0CB8),
    /// ClearTextCache(1) (2F0CCC), Clear for each option slot that is not -1
    /// (2F0CE0..2F0D00), and +0x140 = 0 (2F0D28).
    fn release_balloon_messages(&mut self) {
        if let Some(slots) = self.balloon_slots.take() {
            self.text_pool.clear_text_cache(i32::from(TALK_TEXT_ID));
            for slot in slots {
                if slot != -1 {
                    self.text_pool.clear(slot);
                }
            }
        }
    }

    /// The cell search of PutText (USA2B9340..2B9408) for every glyph of an
    /// option message in draw order, with the running message's id (the
    /// balloon branch of SetDefaultTextParam copies +0x0D, 2EB804..2EB81C).
    /// Answers the draw indices that found no cell. A choice that makes no
    /// messages (`_CbWaitSelect`, 0x22) touches no cell.
    fn option_glyph_cells(
        &mut self,
        page: &LaidPage,
        creates_messages: bool,
    ) -> std::collections::BTreeSet<usize> {
        let mut dropped = std::collections::BTreeSet::new();
        if !creates_messages {
            return dropped;
        }
        for draw_index in 0..page.drawn {
            let Some(placed) = page.placed(draw_index).copied() else {
                continue;
            };
            if placed.kind != DrawKind::Glyph {
                continue;
            }
            let key = glyph_key(placed.word, placed.font_page);
            if self.text_pool.put_glyph(TALK_TEXT_ID, key) == GlyphCell::Dropped {
                dropped.insert(draw_index);
            }
        }
        dropped
    }

    /// PutText's cell search (USA2B9340..2B9408) for the running message's
    /// glyph at `draw_index`, as it is drawn. With no cell the glyph has no
    /// sprite and the pen moves one glyph box (2B9850..2B9860), so the
    /// message is laid again with the glyph dropped.
    fn glyph_cell(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        draw_index: usize,
    ) {
        if self.page_index.is_none() {
            return;
        }
        let Some(placed) = self.page.placed(draw_index).copied() else {
            return;
        };
        if placed.kind != DrawKind::Glyph {
            return;
        }
        let key = glyph_key(placed.word, placed.font_page);
        if self.text_pool.put_glyph(TALK_TEXT_ID, key) != GlyphCell::Dropped {
            return;
        }
        self.page_dropped.insert(draw_index);
        if !self.relay_page(packet, metrics) {
            // A page laid from another packet (a taken Jump): no sprite for
            // the glyph, the positions as they are.
            for line in &mut self.page.lines {
                for glyph in &mut line.glyphs {
                    if glyph.draw_index == draw_index {
                        glyph.dropped = true;
                    }
                }
            }
        }
    }

    /// Lay the running message again from its pages, its Proper words and
    /// its dropped glyphs. False when the pages belong to another packet.
    fn relay_page(&mut self, packet: &MessagePacket<'_>, metrics: &dyn GlyphMetrics) -> bool {
        let Some((source, first, last)) = self.page_span else {
            return false;
        };
        if source != packet.index {
            return false;
        }
        match packet.layout_span_with_proper(
            first..=last,
            self.config.origin,
            metrics,
            &self.page_proper,
            &self.page_dropped,
        ) {
            Some(page) => {
                self.page = page;
                true
            }
            None => false,
        }
    }

    fn dispatch(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        token: &Token<'_>,
        held: bool,
        voice: &mut dyn VoiceSink,
    ) -> io::Result<(u32, bool)> {
        if let Some(word) = token.glyph() {
            self.character_lip(word);
            if self.character_callback_consumes_without_drawing() {
                self.hidden_glyph = true;
                return Ok((0, true));
            }
            if !self.hidden_glyph {
                self.glyph_cell(packet, metrics, self.revealed);
                self.revealed += 1;
            }
            return Ok((0, true));
        }
        let (Some(opcode), Some(subcode), Some(dispatch)) =
            (token.opcode(), token.subcode(), token.dispatch())
        else {
            return Ok((0, false));
        };

        match (opcode, subcode) {
            (0x00, _) => {
                self.end_message();
                return Ok((result::TERMINATE, false));
            }
            (0x01, _) => {
                if !self.hidden_glyph {
                    self.revealed += 1;
                }
                return Ok((0, true));
            }
            (0x02, 0x20) => {
                if let Some(colour) = read_word(token, 2) {
                    self.style.colour = colour;
                }
                return Ok((0, false));
            }
            (0x02, 0x21) => {
                if let Some(shadow) = read_word(token, 2) {
                    self.style.shadow = shadow;
                }
                return Ok((0, false));
            }
            // PutText USA2B8FD0..2B9010 for any subcode (CTalk's command
            // table entry 3 is the empty 2F32D0): the low bit scales.
            (0x03, _) => {
                if let (Some(width), Some(height)) = (token.half(2), token.half(4)) {
                    self.style.dimensions = super::packet::scaled_dimensions(
                        self.style.dimensions,
                        subcode,
                        width,
                        height,
                    );
                }
                return Ok((0, false));
            }
            (0x05, _) => {
                self.style.font_page = (subcode & 0x0F) % 3;
                return Ok((0, false));
            }
            (0x07, 0x10) => {
                if let Some(speed) = token.half(2) {
                    self.speed = u32::from(speed);
                    self.style.speed = self.speed;
                }
                return Ok((0, false));
            }
            (0x09, subcode) if subcode & 1 == 0 => {
                if let Some(mask) = token.half(2) {
                    self.style.speed = self.speed;
                    self.saved_style = Some(SavedTextState::new(mask, self.style, [0, 0]));
                }
                return Ok((0, false));
            }
            (0x09, _) => {
                if let Some(mask) = token.half(2)
                    && let Some(saved) = self.saved_style.take()
                {
                    self.style.speed = self.speed;
                    saved.restore_style(mask, &mut self.style);
                    self.speed = self.style.speed;
                }
                return Ok((0, false));
            }
            (0x0A, _) => return Ok((0, false)),
            _ => {}
        }
        match dispatch {
            0x06 => {
                if let Some(value) = token.half(2) {
                    self.signal = value;
                    self.events.push(MessageEvent::Signal { value });
                }
                Ok((0, false))
            }
            0x10 => {
                let selector = token.half(2).unwrap_or(0);
                let resolved = self.resolve_speaker(packet, selector, token.offset);

                let previous = self.speaker_index;
                self.speaker_index = resolved.map(|(index, _)| index);
                self.speaker_entry = resolved.map(|(_, entry)| entry);
                self.speaker_mode = token.half(4).unwrap_or(0);

                let action = match self.speaker_mode & 3 {
                    0 => BustupAction::Create { parameter: 0xFF },
                    2 => BustupAction::Create { parameter: 0x00 },
                    3 => BustupAction::Create { parameter: 0x01 },
                    _ => BustupAction::None,
                };
                self.events.push(MessageEvent::Speaker {
                    selector,
                    speaker: self.speaker_index,
                    entry: self.speaker_entry,
                    mode: self.speaker_mode,
                    previous,
                    action: resolved.is_some().then_some(action),
                });
                if resolved.is_some() && matches!(action, BustupAction::Create { .. }) {
                    self.request_clone_yield();
                }
                Ok((0, false))
            }
            0x11 => {
                let speaker = self.speaker_of(packet, token);
                let mode = token.byte(4).unwrap_or(0);
                let action = match mode {
                    0 => BustupAction::Release,
                    1 => BustupAction::Create { parameter: 0xFF },
                    2 => BustupAction::Create { parameter: 0x00 },
                    3 => BustupAction::Create { parameter: 0x01 },
                    _ => BustupAction::None,
                };
                if let Some(index) = speaker
                    && let Some(state) = self.portraits.get_mut(index)
                {
                    state.last_mode = Some(mode);
                    match action {
                        BustupAction::Release => {
                            state.visible = false;
                            state.create_parameter = None;
                        }
                        BustupAction::Create { parameter } => {
                            state.visible = true;
                            state.create_parameter = Some(parameter);
                        }
                        BustupAction::None => {}
                    }
                }
                self.events.push(MessageEvent::BustupVisibility {
                    speaker,
                    mode,
                    action,
                });
                if speaker.is_some() && matches!(action, BustupAction::Create { .. }) {
                    self.request_clone_yield();
                }
                Ok((0, false))
            }
            0x12 | 0x13 => {
                let speaker = self.speaker_of(packet, token);
                let direction = dispatch == 0x12;
                if let Some(index) = speaker
                    && let Some(state) = self.portraits.get_mut(index)
                {
                    if direction {
                        state.direction_requests += 1;
                    } else {
                        state.position_requests += 1;
                    }
                }
                self.events
                    .push(MessageEvent::BustupLookup { speaker, direction });
                Ok((0, false))
            }
            0x14 => {
                let speaker = self.speaker_of(packet, token);
                let word = token.half(4).unwrap_or(0);
                self.events.push(MessageEvent::Face {
                    speaker,
                    kind: (word >> 8) as u8,
                    value: (word & 0xFF) as u8,
                });
                Ok((0, false))
            }
            0x15 => {
                let speaker = self.speaker_of(packet, token);
                let mouth_mode = if token.half(4).unwrap_or(0) & 1 != 0 {
                    12
                } else {
                    13
                };
                self.events.push(MessageEvent::Speak {
                    speaker,
                    mouth_mode,
                });
                Ok((0, false))
            }
            0x16 => {
                let speaker = self.speaker_of(packet, token);
                let word = token.half(4).unwrap_or(0);
                self.events.push(MessageEvent::SpeakingCycle {
                    speaker,
                    low: (word & 0xFF) as u8,
                    high: ((word as i16) >> 8) as u8,
                });
                Ok((0, false))
            }
            0x17 => {
                let speaker = self.speaker_of(packet, token);
                self.events.push(MessageEvent::Emotion {
                    speaker,
                    raw: token.half(4).unwrap_or(0),
                });
                Ok((0, false))
            }
            0x1A => {
                let speaker = self.speaker_of(packet, token);
                self.events.push(MessageEvent::EyeMove {
                    speaker,
                    raw: token.half(4).unwrap_or(0),
                });
                Ok((0, false))
            }
            0x1C => {
                let speaker = self.speaker_of(packet, token);
                self.events.push(MessageEvent::EyeNumber {
                    speaker,
                    eye: token.byte(4).unwrap_or(0),
                });
                Ok((0, false))
            }
            0x1D => {
                let speaker = self.speaker_of(packet, token);
                let count = token.half(4).unwrap_or(0);
                if let Some(index) = speaker
                    && let Some(state) = self.portraits.get_mut(index)
                {
                    state.release_count = count;
                }
                self.events
                    .push(MessageEvent::BustupReleaseCount { speaker, count });
                // _CbBupReleaseCount USA2F2A40 stores the count at `+0x1BC +
                // 2 * byte`, the byte being GetCharaNo's (2F12E0: selector
                // low byte - 1, or 0xFF for 0) whatever the character. Past
                // the ten counts the halfword lands in later CTalk fields.
                Ok((
                    self.release_count_overflow(token.half(2).unwrap_or(0), count),
                    false,
                ))
            }
            0x1E => {
                let mode = u16::from(token.byte(4).unwrap_or(0));
                let window = if mode & 8 != 0 { 5 } else { 6 };
                let resolved =
                    self.resolve_speaker(packet, token.half(2).unwrap_or(0), token.offset);
                // _CbNameWindow2F296C passes the speaker's number for source 1;
                // the plate keeps this copy until the next name command.
                let words = resolved
                    .filter(|_| mode & 3 == 1)
                    .and_then(|(_, entry)| self.proper_speaker_names.get(&entry.character))
                    .map(|words| {
                        let mut name = [0; 16];
                        for (target, word) in name.iter_mut().zip(words) {
                            *target = *word;
                        }
                        name
                    });
                // USA 2F28E8: Voices 3, or 2 once this page's voice started
                // (+0x2B), moves the plate to y 0xB8 on the bust-up's other
                // side; without a bust-up nothing is sent.
                let flipped = mode & 3 != 0
                    && resolved.is_some()
                    && self.character_callback_consumes_without_drawing();
                let name = NameWindow {
                    mode,
                    window,
                    y: if flipped {
                        0xB8
                    } else {
                        token.signed_half(6).unwrap_or(0)
                    },
                    message: token.half(8).unwrap_or(0),
                    speaker: resolved.map(|(index, _)| index),
                    name: words,
                    flipped,
                };
                self.name_window_before = flipped.then_some(self.name_window).flatten();
                self.name_window = (mode & 3 != 0 && name.speaker.is_some()).then_some(name);
                self.events.push(MessageEvent::NameWindow(name));
                Ok((0, false))
            }
            0x20 => Ok((self.wait_time(token, held, voice), false)),
            0x22 | 0x24 => Ok((self.selection(packet, metrics, token, dispatch)?, false)),
            0x23 => {
                self.skip_lock |= 4;
                self.events.push(MessageEvent::ProhibitSkip);
                Ok((0, false))
            }
            0x25 => Ok((self.sentence(packet, metrics, token, voice), false)),
            0x26 => {
                if self
                    .proper_active
                    .as_ref()
                    .is_none_or(|(offset, _, _)| *offset != token.offset)
                {
                    let Some(words) = self.callback_proper_words(token.offset) else {
                        if self.strict_accuracy {
                            let mut fault = crate::accuracy::UnsupportedBehavior::new(
                                "WG04",
                                format!(
                                    "proper-noun source at RMF byte {} is unavailable",
                                    token.offset
                                ),
                                self.accuracy_tick,
                            );
                            fault.opcode = Some(0x89);
                            fault.offset = Some(token.offset);
                            return Err(fault.into_error());
                        }
                        self.diagnostics.push(MessageDiagnostic::RecordUnsimulated {
                            code: "message.proper.source_unavailable",
                            callback: callback_name(dispatch),
                            dispatch,
                            offset: token.offset,
                            note: "the live Proper name/number provider could not resolve this record",
                        });
                        return Ok((0, false));
                    };
                    self.events.push(MessageEvent::ProperNoun {
                        offset: token.offset,
                    });
                    self.proper_active = Some((token.offset, 0, words));
                }
                let hide_glyph = self.character_callback_consumes_without_drawing();
                let Some((_, index, words)) = self.proper_active.as_mut() else {
                    return Ok((0, false));
                };
                if *index >= words.len() {
                    self.proper_active = None;
                    return Ok((0, false));
                }
                // The redirected stream's characters reach the same callback.
                let word = words[*index];
                if word.to_le_bytes()[0] >= super::tokens::RECORD_LOW_BYTE_MAX {
                    self.character_lip(word);
                }
                let Some((_, index, words)) = self.proper_active.as_mut() else {
                    return Ok((0, false));
                };
                if hide_glyph && words[*index] != 1 {
                    self.hidden_glyph = true;
                } else if !self.hidden_glyph {
                    let draw_index = self.revealed;
                    self.glyph_cell(packet, metrics, draw_index);
                    self.revealed += 1;
                }
                let Some((_, index, words)) = self.proper_active.as_mut() else {
                    return Ok((0, false));
                };
                *index += 1;
                if *index < words.len() {
                    Ok((result::KEEP_POINTER, true))
                } else {
                    self.proper_active = None;
                    Ok((0, true))
                }
            }
            0x27 => {
                if !self.jump_defer {
                    if self.strict_accuracy {
                        let mut fault = crate::accuracy::UnsupportedBehavior::new(
                            "WG05",
                            format!(
                                "RMF jump control flow at RMF byte {} needs interpreter ownership",
                                token.offset
                            ),
                            self.accuracy_tick,
                        );
                        fault.opcode = Some(0x89);
                        return Err(fault.into_error());
                    }
                    self.end_message();
                    return Ok((result::TERMINATE, false));
                }
                let read = |at| token.half(at).unwrap_or(0);
                let operand = u64::from(read(4))
                    | (u64::from(read(6)) << 16)
                    | (u64::from(read(8)) << 32)
                    | (u64::from(read(10)) << 48);
                let target = u32::from(read(12)) | (u32::from(read(14)) << 16);
                self.pending_jump = Some(JumpRequest {
                    offset: token.offset,
                    condition: token.byte(2).unwrap_or(0),
                    operand,
                    target,
                });
                self.events.push(MessageEvent::Jump {
                    offset: token.offset,
                });
                // Yield to the owner without ending the message. The cursor
                // already advances past this record on the false branch.
                Ok((result::TERMINATE, false))
            }
            0x28 => {
                // USA CTalk::_CbPlaySe 2F1440: cfg[0] voices bit0 (mode1)
                // returns before every RMF PlaySe, including ordinary banks.
                // No SE slot is armed, so existing authored text/wait rules
                // remain authoritative instead of inventing a silent voice.
                if self.config.message_speed & 1 != 0 {
                    return Ok((0, false));
                }
                let channel = token.byte(2).unwrap_or(0);
                let id = token.half(4).unwrap_or(0);
                let speaker = self.speaker_index;

                let bank = if channel >= 0x10 {
                    i32::from(channel) - 32
                } else {
                    i32::from(channel)
                };
                if bank == VOICE_BANK {
                    if voice.play_voice(id, speaker) || self.voice_playing {
                        self.voice_state = 1;
                    }
                } else {
                    voice.play_sound(bank, id);
                }
                self.events.push(MessageEvent::PlaySound {
                    channel,
                    id,
                    speaker,
                    lip: self.speaker_mode & 4 == 0,
                });
                Ok((0, false))
            }
            _ => Ok((0, false)),
        }
    }

    /// The CTalk fields `_CbBupReleaseCount`'s halfword reaches past its ten
    /// counts (+0x1BC..+0x1CF), by GetCharaNo's byte `b`, and the callback
    /// result that follows from them (the dispatcher 2F3230 clears +0x1E0,
    /// calls the callback and answers +0x1E0, 2F32A4):
    /// - b 10..=14: the camera-side bytes +0x1D0.. (CalcuCamSide 2EB8B0,
    ///   read by CreateBustup 2EB5B8), low byte then high byte;
    /// - b 15: +0x1DA, the speaker mode byte (_CbSpeaker 2F3018), and +0x1DB;
    /// - b 18 / 19: the low / high halfword of the result word +0x1E0.
    ///
    /// b 16 and 17 overwrite the pointer at +0x1DC and b >= 20 (0xFF for
    /// selector 0) fields not identified; those are left out.
    fn release_count_overflow(&mut self, selector: u16, count: u16) -> u32 {
        let byte = (selector as u8).wrapping_sub(1);
        let [low, high] = count.to_le_bytes();
        match byte {
            10..=14 => {
                let first = 2 * usize::from(byte - 10);
                for (index, value) in [(first, low), (first + 1, high)] {
                    if let Some(side) = self.camera_side.get_mut(index) {
                        *side = value as i8;
                    }
                }
                0
            }
            15 => {
                self.speaker_mode = u16::from(low);
                0
            }
            18 => u32::from(count),
            19 => u32::from(count) << 16,
            _ => 0,
        }
    }

    fn speaker_of(&mut self, packet: &MessagePacket<'_>, token: &Token<'_>) -> Option<usize> {
        let selector = token.half(2).unwrap_or(0);
        self.resolve_speaker(packet, selector, token.offset)
            .map(|(index, _)| index)
    }

    fn resolve_speaker(
        &mut self,
        packet: &MessagePacket<'_>,
        selector: u16,
        offset: usize,
    ) -> Option<(usize, SpeakerEntry)> {
        if selector == 0 {
            return None;
        }
        match packet.speaker(selector) {
            Some((index, entry)) => {
                let entry = if entry.character == 0 {
                    self.config.default_character
                } else {
                    entry
                };
                Some((index, entry))
            }
            None => {
                self.diagnostics.push(MessageDiagnostic::SpeakerOutOfRange {
                    code: "message.speaker.out_of_range",
                    offset,
                    selector,
                    speaker_count: packet.speakers.len(),
                });
                None
            }
        }
    }

    fn sentence(
        &mut self,
        packet: &MessagePacket<'_>,
        metrics: &dyn GlyphMetrics,
        token: &Token<'_>,
        voice: &mut dyn VoiceSink,
    ) -> u32 {
        let page = packet
            .pages
            .iter()
            .position(|spec| spec.offset == token.offset);
        // _CbSentence USA2F1BB4..2F1BF4: SetDefaultTextParam copies the
        // running message into the template and TextOut takes a slot for the
        // next page while the old message still holds its own. With none the
        // callback answers 0xFF (2F1C00..2F1C0C) and nothing else happens:
        // the old message reads on past this record into the next page.
        let slot = self.text_pool.text_out(TALK_TEXT_ID);
        if slot < 0 {
            match (page, self.page_span) {
                (Some(next), Some((source, first, _))) if source == packet.index => {
                    self.page_span = Some((source, first, next));
                    for (offset, words) in &self.proper_words {
                        self.page_proper
                            .entry(*offset)
                            .or_insert_with(|| words.clone());
                    }
                    self.relay_page(packet, metrics);
                }
                (Some(next), None) => {
                    // RmfStart's own message reads the first page: its style
                    // is the template's with the records before it, which
                    // is the page's split style.
                    self.page_span = Some((packet.index, next, next));
                    self.page_index = Some(next);
                    self.page_dropped.clear();
                    self.page_proper = self.proper_words.clone();
                    self.relay_page(packet, metrics);
                }
                _ => {}
            }
            return result::STOP;
        }
        // 2F1C68..2F1C94: ClearTextCache(1), StopTypeSe, +0x24 = the new
        // slot; result 0x802 makes PutText free the old message's slot
        // (2B98A0..2B9908).
        self.text_pool.clear_text_cache(i32::from(TALK_TEXT_ID));
        if self.text_slot > 0 {
            self.text_pool.clear(self.text_slot);
        }
        self.text_slot = slot;
        voice.stop_voice();
        self.page_index = page.or(self.page_index);
        self.revealed = 0;
        self.hidden_glyph = false;

        self.speed &= TEXT_OUT_SPEED_MASK;
        self.budget = i32::try_from(self.speed).unwrap_or(i32::MAX);

        self.skip_lock &= !8;
        if let Some(index) = page {
            self.page_span = Some((packet.index, index, index));
            self.page_dropped.clear();
            self.page_proper = self.proper_words.clone();
            self.page = packet
                .layout_span_with_proper(
                    index..=index,
                    self.config.origin,
                    metrics,
                    &self.page_proper,
                    &self.page_dropped,
                )
                .unwrap_or_default();
            for line in &self.page.lines {
                for word in &line.unmapped {
                    self.diagnostics.push(MessageDiagnostic::GlyphUnmapped {
                        code: "message.glyph.unmapped",
                        word: *word,
                    });
                }
            }
            self.events.push(MessageEvent::PageStarted { page: index });
        }
        result::FREE_SLOT | result::TERMINATE
    }

    fn wait_time(&mut self, token: &Token<'_>, _held: bool, voice: &mut dyn VoiceSink) -> u32 {
        // USA2F2668 and 2F2750 read talk+0x10E, the frame's latch.
        let trigger = self.trigger_latch;
        let duration = token.half(2).unwrap_or(0);
        let flags = token.half(4).unwrap_or(0);
        let first_visit = self.wait_timer == 0.0 && duration != 0;
        if first_visit {
            self.wait_flags = (flags & 0xFD) as u8;
            self.wait_timer = if duration == 0xFFFF {
                NEVER
            } else {
                f32::from(duration)
            };

            self.skip_lock |= 2;
            if self.mes_flags & 1 != 0 {
                self.mes_flags &= !1;
                self.budget = i32::try_from(self.speed).unwrap_or(i32::MAX);
            }
            self.mes_flags |= 4;

            self.cursor_frames = (self.wait_flags & 1 != 0
                && (self.config.message_speed < 2 || self.voice_state == 0))
                .then_some(0.0);
        } else if duration != 0
            && let Some(frames) = self.cursor_frames.as_mut()
        {
            *frames += self.config.sync;
        }

        if self.voice_state == 1 {
            let mut answer = voice.is_playing_se();
            if self.voice_playing {
                // The caller-owned standing answer: a channel it knows is
                // sounding still occupies its SE slot, which is `ALLOCATED`.
                answer = answer.max(slot::ALLOCATED);
            }

            if let Some(second) = voice.is_playing_se_secondary() {
                answer = dual_lane_answer(answer, second);
            }
            if answer & 2 != 0 {
                return result::KEEP_POINTER | result::WAIT_FRAME;
            }
            if flags & 2 == 0 {
            } else if trigger && self.config.message_speed != 2 {
                self.voice_state = 3;
            } else if answer != slot::FREE {
                return result::KEEP_POINTER | result::WAIT_FRAME;
            } else {
                if self.config.message_speed == 0 || self.config.message_speed == 2 {
                    self.wait_timer = VOICE_POST_DWELL;
                    self.voice_state = 3;
                }
            }
        }
        if duration == 0 {
            return 0;
        }
        if self.wait_timer != NEVER {
            self.wait_timer -= self.config.sync;
        }
        if self.wait_timer <= 0.0 || (self.wait_flags & 1 != 0 && trigger) {
            self.wait_timer = 0.0;
            self.wait_flags = 0;
            self.skip_lock &= !2;
            self.mes_flags &= !4;
            // WaitCommandExit USA2F1268..2F1270 zeroes the latch.
            self.trigger_latch = false;

            self.cursor_frames = None;
            return 0;
        }
        result::KEEP_POINTER | result::WAIT_FRAME
    }
}

fn read_word(token: &Token<'_>, at: usize) -> Option<u32> {
    let bytes = token.raw.get(at..at + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

#[cfg(test)]
#[path = "../../tests/unit/message/regional_balloon.rs"]
mod regional_balloon;

#[cfg(test)]
#[path = "../../tests/unit/message/talk_end_tests.rs"]
mod talk_end_tests;

#[cfg(test)]
#[path = "../../tests/unit/message/talk_text_pool_tests.rs"]
mod talk_text_pool_tests;

#[cfg(test)]
#[path = "../../tests/unit/message/talk_clone_yield_tests.rs"]
mod talk_clone_yield_tests;
