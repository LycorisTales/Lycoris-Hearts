//! Script-visible movie-manager state and the host request boundary.
//!
//! This module owns the part of movie playback that belongs to the game
//! simulation. It does not decrypt, demux, decode, present, or play audio.
//! A host consumes [`MovieRequestRecord`] values and returns explicit
//! [`MovieFeedback`] at a later Run boundary. Until that feedback reports an
//! end or a failure, the manager stays active and trigger type `0x0B` keeps
//! the script waiting.
use crate::commands::DecodedCommand;

pub const MOVIE_FINISHED: i32 = i32::MAX;

pub const MOVIE_COUNT: u16 = 10;

pub const NO_PROGRESS_VSYNCS: f32 = 900.0;

pub const PAD_START: u16 = 0x0008;
pub const PAD_CIRCLE: u16 = 0x2000;
pub const PAD_CROSS: u16 = 0x4000;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovieMetadata {
    pub width: u16,
    pub height: u16,
    pub scale_x: f32,
    pub scale_y: f32,
    pub decrypt_and_audio: bool,
    pub skippable: bool,
}

impl Default for MovieMetadata {
    fn default() -> Self {
        Self {
            width: 640,
            height: 448,
            scale_x: 0.9,
            scale_y: 1.0,
            decrypt_and_audio: true,
            skippable: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlayMovieCommand {
    pub id: u16,
    pub x: i16,
    pub y: i16,
    pub extra: u32,
}

#[must_use]
pub fn decode_play(command: &DecodedCommand) -> Option<PlayMovieCommand> {
    let id = command.operands.first().copied()? as u16;
    let packed = command.operands.get(1).copied()?;
    let extra = command.operands.get(2).copied()?;
    Some(PlayMovieCommand {
        id,
        x: packed as u16 as i16,
        y: (packed >> 16) as u16 as i16,
        extra,
    })
}

/// The complete play request a host needs to open and present one movie.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MoviePlayRequest {
    pub id: u16,

    pub toc_file: u32,
    pub x: i32,
    pub y: i32,

    pub depth: u32,
    pub widescreen: bool,
    pub metadata: MovieMetadata,
}

/// Why the manager asked an already-started host player to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MovieStopReason {
    Script,

    Watchdog,

    Pad,
}

/// One host action emitted by the manager.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MovieRequestKind {
    Play(MoviePlayRequest),
    Stop { reason: MovieStopReason },
}

/// One bounded host request. `generation + serial` is the ownership token:
/// feedback for an earlier Play or a retired session cannot mutate the live
/// manager.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovieRequestRecord {
    pub tick: u64,
    pub generation: u64,
    pub serial: u64,
    pub kind: MovieRequestKind,
}

/// Explicit controller input consumed once at a Run boundary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MovieInput {
    pub buttons: u16,
}

impl MovieInput {
    #[must_use]
    pub const fn new(buttons: u16) -> Self {
        Self { buttons }
    }

    /// CMovieManager::Run USA2BDC4C..2BDC5C: the repeat word (Radi+0x54C)
    /// and 0x6008, which is Cross, Circle or Start, stops a skippable movie.
    #[must_use]
    pub const fn skip_pressed(self) -> bool {
        self.buttons & (PAD_START | PAD_CIRCLE | PAD_CROSS) != 0
    }
}

/// What the decoder/presenter reports about the active request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MovieFeedbackKind {
    Started,

    Presented {
        frames: u32,
    },

    NaturalEnd,

    /// The host's explicit source-qualified policy omitted this request before
    /// opening a decoder. No decoded or painted movie frame is claimed.
    Omitted,

    StartFailed,
}

/// Feedback is qualified by the exact Play ownership token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MovieFeedback {
    pub generation: u64,
    pub serial: u64,
    pub kind: MovieFeedbackKind,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovieState {
    pub state_4c: bool,
    /// Presented-picture count or [`MOVIE_FINISHED`].
    pub presented_5c: i32,
    /// Previous presented count, manager `+0x60`.
    pub previous_60: i32,
    /// No-progress VSync accumulator, manager `+0x64`.
    pub watchdog_64: f32,
    pub active_id: Option<u16>,
    pub request_serial: u64,
    pub request_generation: u64,
    pub skippable: bool,
}

impl Default for MovieState {
    fn default() -> Self {
        Self {
            state_4c: false,
            presented_5c: MOVIE_FINISHED,
            previous_60: 0,
            watchdog_64: 0.0,
            active_id: None,
            request_serial: 0,
            request_generation: 1,
            skippable: true,
        }
    }
}

impl MovieState {
    #[must_use]
    pub fn trigger_holds(self, flags: u16, payload: u32) -> bool {
        match flags {
            0 => self.state_4c,
            1 => self.state_4c && self.presented_5c < 3,
            _ => (self.presented_5c as f32) < f32::from_bits(payload),
        }
    }

    /// Fold exactly the checkpointed manager fields, preserving float bits.
    pub fn fold_digest(self, word: &mut dyn FnMut(u32)) {
        word(u32::from(self.state_4c));
        word(self.presented_5c as u32);
        word(self.previous_60 as u32);
        word(self.watchdog_64.to_bits());
        word(self.active_id.map_or(u32::MAX, u32::from));
        word(self.request_serial as u32);
        word((self.request_serial >> 32) as u32);
        word(self.request_generation as u32);
        word((self.request_generation >> 32) as u32);
        word(u32::from(self.skippable));
    }

    #[must_use]
    pub fn pristine(self) -> bool {
        self == Self::default()
    }
}

/// Everything one Run publishes to the host.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MoviePublication {
    pub tick: u64,
    pub generation: u64,
    pub sync: f32,
    pub requests: Vec<MovieRequestRecord>,
    pub state: MovieState,
    pub requests_dropped: u64,
}

impl Default for MoviePublication {
    fn default() -> Self {
        Self {
            tick: 0,
            generation: 1,
            sync: 0.0,
            requests: Vec::new(),
            state: MovieState::default(),
            requests_dropped: 0,
        }
    }
}

impl MoviePublication {
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.requests.capacity() * std::mem::size_of::<MovieRequestRecord>()
    }
}

/// A successful play, a defined no-op, or the exact manager-side refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PlayOutcome {
    Started { serial: u64 },
    NoOp,
    Failed(PlayFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PlayFailure {
    AlreadyActive,
    IdOutOfRange,
    RequestLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FeedbackOutcome {
    None,
    Applied,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MovieManager {
    state: MovieState,
    requests: Vec<MovieRequestRecord>,
    requests_dropped: u64,
}

impl MovieManager {
    #[must_use]
    pub fn state(&self) -> MovieState {
        self.state
    }

    pub fn set_generation(&mut self, generation: u64) {
        if !self.state.state_4c {
            self.state.request_generation = generation;
        }
    }

    pub fn play(
        &mut self,
        tick: u64,
        generation: u64,
        command: PlayMovieCommand,
        widescreen: bool,
        request_limit: usize,
    ) -> PlayOutcome {
        if command.id == 0 {
            return PlayOutcome::NoOp;
        }
        if self.state.state_4c {
            return PlayOutcome::Failed(PlayFailure::AlreadyActive);
        }
        if command.id > MOVIE_COUNT {
            return PlayOutcome::Failed(PlayFailure::IdOutOfRange);
        }
        if self.requests.len() >= request_limit {
            self.requests_dropped = self.requests_dropped.saturating_add(1);
            self.settle();
            return PlayOutcome::Failed(PlayFailure::RequestLimit);
        }
        let serial = self.state.request_serial.saturating_add(1);
        let metadata = MovieMetadata::default();
        let request = MoviePlayRequest {
            id: command.id,
            toc_file: u32::from(command.id) + 7,
            x: i32::from(command.x) + 0x800,
            y: i32::from(command.y) + 0x800,
            depth: 0x00ff_ffffu32.wrapping_sub(command.extra),
            widescreen,
            metadata,
        };
        self.requests.push(MovieRequestRecord {
            tick,
            generation,
            serial,
            kind: MovieRequestKind::Play(request),
        });
        self.state = MovieState {
            state_4c: true,
            presented_5c: 0,
            previous_60: 0,
            watchdog_64: 0.0,
            active_id: Some(command.id),
            request_serial: serial,
            request_generation: generation,
            skippable: metadata.skippable,
        };
        PlayOutcome::Started { serial }
    }

    pub fn run(
        &mut self,
        tick: u64,
        sync: f32,
        input: MovieInput,
        feedback: Option<MovieFeedback>,
        request_limit: usize,
    ) -> FeedbackOutcome {
        let old_presented = self.state.presented_5c;
        let feedback_outcome = match feedback {
            None => FeedbackOutcome::None,
            Some(feedback)
                if !self.state.state_4c
                    || feedback.generation != self.state.request_generation
                    || feedback.serial != self.state.request_serial =>
            {
                FeedbackOutcome::Stale
            }
            Some(feedback) => {
                match feedback.kind {
                    MovieFeedbackKind::Started => {}
                    MovieFeedbackKind::Presented { frames } => {
                        self.state.presented_5c = i32::try_from(frames).unwrap_or(i32::MAX - 1);
                    }
                    MovieFeedbackKind::NaturalEnd
                    | MovieFeedbackKind::Omitted
                    | MovieFeedbackKind::StartFailed => {
                        self.settle();
                    }
                }
                FeedbackOutcome::Applied
            }
        };
        if !self.state.state_4c {
            return feedback_outcome;
        }
        self.state.previous_60 = old_presented;
        if self.state.presented_5c == old_presented {
            self.state.watchdog_64 += sync;
            if self.state.watchdog_64 >= NO_PROGRESS_VSYNCS {
                self.stop(tick, MovieStopReason::Watchdog, request_limit);
                return feedback_outcome;
            }
        } else {
            self.state.watchdog_64 = 0.0;
        }
        if self.state.skippable && input.skip_pressed() {
            self.stop(tick, MovieStopReason::Pad, request_limit);
        }
        feedback_outcome
    }

    pub fn stop(&mut self, tick: u64, reason: MovieStopReason, request_limit: usize) -> bool {
        if !self.state.state_4c {
            return false;
        }
        if self.requests.len() < request_limit {
            self.requests.push(MovieRequestRecord {
                tick,
                generation: self.state.request_generation,
                serial: self.state.request_serial,
                kind: MovieRequestKind::Stop { reason },
            });
        } else {
            self.requests_dropped = self.requests_dropped.saturating_add(1);
        }
        self.settle();
        true
    }

    fn settle(&mut self) {
        self.state.state_4c = false;
        self.state.presented_5c = MOVIE_FINISHED;
        self.state.previous_60 = 0;
        self.state.watchdog_64 = 0.0;
        self.state.active_id = None;
    }

    pub fn take_publication(&mut self, tick: u64, generation: u64, sync: f32) -> MoviePublication {
        MoviePublication {
            tick,
            generation,
            sync,
            requests: std::mem::take(&mut self.requests),
            state: self.state,
            requests_dropped: self.requests_dropped,
        }
    }

    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.requests.capacity() * std::mem::size_of::<MovieRequestRecord>()
    }
}
