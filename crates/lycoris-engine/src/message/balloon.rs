use super::paf;
use std::ops::Range;

pub const COUNT_MASK: u8 = 0x7F;

pub const CANCEL_FLAG: u8 = 0x80;

pub const MAX_OPTIONS: usize = 4;

pub const MIN_BALLOON_OPTIONS: u8 = 2;
/// The other half of that gate.
pub const MAX_BALLOON_OPTIONS: u8 = 4;

pub const OPEN_FRAMES: f32 = 18.0;

pub const REPEAT_DELAY_FRAMES: f32 = 12.0;

pub const REPEAT_INTERVAL_FRAMES: f32 = 3.0;

pub const CURSOR_TARGET_FRAMES: u16 = 4;

pub const SELECTED_TEXT_COLOUR: u32 = 0x8010_2030;

pub const UNSELECTED_TEXT_COLOUR: u32 = 0x4030_3030;

pub const SELECTED_FRAME_COLOUR: u32 = 0x8080_8080;

pub const UNSELECTED_FRAME_COLOUR: u32 = 0x4080_8080;

pub const FRAME_SPRITES: usize = 4;

pub const FRAME_Z_BASE: u32 = 55;

pub const DECORATION_Z_BASE: u32 = 64;

pub const OPTION_STAGGER_FRAMES: f32 = 20.0;

pub const DECORATION_STAGGER_FRAMES: f32 = 10.0;

pub const DECORATION_START_CLOCKS: [f32; 2] = [50.0, 0.0];

pub const DECORATION_SPAN: f32 = 100.0;

pub const DECORATION_STEP: f32 = 1.5;

pub const DECORATION_SCALE_BASE: f32 = 0.5;
/// The gain half of that expression.
pub const DECORATION_SCALE_GAIN: f32 = 0.8;

pub const DECORATION_ALPHA_MAX: f32 = 128.0;

pub const JITTER_RANGE: i32 = 300;

pub const JITTER_DIVISOR: f32 = 100.0;

pub const JITTER_MODULUS: f32 = 5.0;

pub const JITTER_PERIOD: (i32, i32) = (10, 20);

pub const TEXT_ANCHOR: [i32; 2] = [128, 69];

pub const TEXT_BOX: [i32; 2] = [256, 139];

pub const POINTS: [[&[[i16; 2]]; 3]; 3] = [
    [
        &[[-119, -154], [-90, -44]],
        &[[-146, -199], [-84, -102], [-68, 6]],
        &[[-167, -230], [-82, -144], [-96, -44], [-49, 62]],
    ],
    [
        &[[-160, -30], [-160, -30]],
        &[[-143, -66], [-120, -23], [-94, 33]],
        &[[-160, -30], [-160, -30], [-160, -30], [-160, -30]],
    ],
    [
        &[[-99, -84], [-70, 26]],
        &[[-102, -82], [-74, -22], [-50, 50]],
        &[[-147, -160], [-62, -74], [-76, 26], [-29, 132]],
    ],
];

#[must_use]
pub fn balloon_position(count: u8, index: u8, style: u8, mirror: u8) -> Option<[i16; 2]> {
    let row = POINTS
        .get(usize::from(style))?
        .get(usize::from(count).checked_sub(2)?)?;
    let point = *row.get(usize::from(index))?;

    let x = if mirror == 1 {
        match style {
            1 | 2 => -point[0],
            0 => -256i16.wrapping_sub(point[0]),
            _ => point[0],
        }
    } else {
        point[0]
    };
    Some([x, point[1]])
}

/// Which record opened the choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BalloonKind {
    Cursor,

    Balloon,
}

impl BalloonKind {
    #[must_use]
    pub const fn dispatch(self) -> u8 {
        match self {
            Self::Cursor => 0x22,
            Self::Balloon => 0x24,
        }
    }
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cursor => "choice_cursor",
            Self::Balloon => "choice_balloon",
        }
    }
}

/// Why a choice ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BalloonOutcome {
    Confirmed,
    /// Circle on a cancellable choice: the timer is forced to zero and the
    /// answer is 0, with `PlaySe(0, 2)`.
    Cancelled,

    TimedOut,
}

/// One `PlaySe(bank, id, 0, NULL, 0, 0, 112, 64, 0)` a choice made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BalloonSe {
    pub bank: i32,
    pub id: u16,
    pub reason: BalloonSeReason,
    /// The `jal` site, so a report never has to be believed.
    pub call_site: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BalloonSeReason {
    Move,

    Confirm,

    Cancel,
}

impl BalloonSeReason {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Confirm => "confirm",
            Self::Cancel => "cancel",
        }
    }
}

/// One option's bubble.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BalloonFrame {
    pub depth: u8,

    pub anchor: [i16; 2],
    /// PAF slot 3 member 3, this option's copy.
    pub sequence: paf::Sequence,

    pub jitter: [f32; 2],
    /// The integer delta the last Run applied, in plane units.
    pub jitter_step: [i32; 2],

    pub jitter_counter: u8,

    pub jitter_period: u8,

    pub text: Range<usize>,

    pub text_colour: u32,
}

impl BalloonFrame {
    #[must_use]
    pub const fn text_depth_offset(&self) -> u32 {
        2 * self.depth as u32 + FRAME_Z_BASE
    }
}

/// One of the two rising decorations.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BalloonDecoration {
    pub travel: f32,
    /// PAF slot 3 member 4, this decoration's copy.
    pub sequence: paf::Sequence,

    pub position: [i16; 2],
    /// `0.5 + 0.8 * travel / 100`.
    pub scale: f32,

    pub colour: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Balloon {
    pub kind: BalloonKind,
    /// The packet byte offset of the record that opened it.
    pub record_offset: usize,

    pub raw: u8,
    /// `cmd+0x02` as authored; 0 is the `0xFFFF` sentinel.
    pub authored_timeout: u16,

    pub timer: f32,

    pub elapsed: f32,

    pub open_clock: f32,

    pub cursor: i32,

    pub points: Vec<[i16; 2]>,

    pub cursor_position: [f32; 2],
    pub cursor_animation_elapsed: f32,
    cursor_target: [f32; 2],
    cursor_step: [f32; 2],
    cursor_runs_left: u16,

    pub halfwords: u32,

    pub mirror: u8,

    pub active: u8,

    pub frames: Vec<BalloonFrame>,
    /// The two rising decorations.
    pub decorations: Vec<BalloonDecoration>,

    pub frame_refused: Option<u8>,
    /// Runs spent with the edge word live — what `window_auto_confirm` counts.
    pub input_runs: u32,
    /// The Run the choice opened on.
    pub opened_tick: u64,
}

impl Balloon {
    #[must_use]
    pub const fn count(&self) -> u8 {
        self.raw & COUNT_MASK
    }

    #[must_use]
    pub const fn cancel_allowed(&self) -> bool {
        self.raw & CANCEL_FLAG != 0
    }
    /// The open animation has run out, so the edge word reaches the arms.
    #[must_use]
    pub fn accepting_input(&self) -> bool {
        self.open_clock <= 0.0
    }

    #[must_use]
    pub fn waits_forever(&self) -> bool {
        self.timer == f32::MAX
    }
}

/// What one Run of a live choice did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BalloonStep {
    Waiting,

    Closed {
        outcome: BalloonOutcome,
        answer: i32,

        skip_halfwords: u32,
    },
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BalloonRuntime {
    live: Option<Balloon>,

    answer: i32,

    answer_elapsed: f32,
    se: Vec<BalloonSe>,
    /// A temporary copy of the session's shared Knuth stream during a Run.
    /// TalkState returns the advanced state to the world after the callback.
    random: Option<crate::rng::EngineRandom>,
    pub opened: u64,
    pub confirmed: u64,
    pub cancelled: u64,
    pub timed_out: u64,
    pub auto_confirms: u64,
    pub moves: u64,
    pub inputs_consumed: u64,
}

impl BalloonRuntime {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Install the world's shared `Random()` state for this message phase.
    /// The advanced state is copied back before any later world consumer runs.
    pub fn set_random_state(&mut self, random: &crate::rng::EngineRandom) {
        self.random = Some(random.clone());
    }

    /// Return the advanced stream and drop the copy. Retail's jitter draws
    /// `Random()` itself (one global stream), so no private copy may outlive
    /// the phase: a later phase without [`Self::set_random_state`] must not
    /// resume from a stale word, and a state never stores one.
    pub fn copy_random_state_to(&mut self, random: &mut crate::rng::EngineRandom) {
        if let Some(state) = self.random.take() {
            *random = state;
        }
    }

    #[must_use]
    pub const fn answer(&self) -> i32 {
        self.answer
    }

    #[must_use]
    pub fn answer_elapsed(&self) -> i32 {
        self.answer_elapsed as i32
    }
    #[must_use]
    pub fn live(&self) -> Option<&Balloon> {
        self.live.as_ref()
    }
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }
    /// A live choice is past its open animation and reading the edge word.
    #[must_use]
    pub fn accepting_input(&self) -> bool {
        self.live.as_ref().is_some_and(Balloon::accepting_input)
    }
    /// Drain the `PlaySe` calls made since the last drain.
    pub fn take_se(&mut self, out: &mut Vec<BalloonSe>) {
        out.append(&mut self.se);
    }

    pub fn reset(&mut self) {
        self.live = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &mut self,
        kind: BalloonKind,
        tick: u64,
        record_offset: usize,
        authored_timeout: u16,
        raw: u8,
        points: Vec<[i16; 2]>,
        stream: &[u8],
        after: usize,
        mirror: u8,
    ) {
        let timer = if authored_timeout == 0 || authored_timeout == 0xFFFF {
            f32::MAX
        } else {
            f32::from(authored_timeout)
        };
        let count = raw & COUNT_MASK;
        let cursor_position = points.first().map_or([0.0; 2], |point| {
            [f32::from(point[0]) - 20.0, f32::from(point[1])]
        });
        let mut balloon = Balloon {
            kind,
            record_offset,
            raw,
            authored_timeout,
            timer,
            elapsed: 0.0,
            open_clock: 0.0,
            cursor: 0,
            points,
            cursor_position,
            cursor_animation_elapsed: 0.0,
            cursor_target: cursor_position,
            cursor_step: [0.0; 2],
            cursor_runs_left: 0,
            halfwords: 0,
            mirror,
            active: 0,
            frames: Vec::new(),
            decorations: Vec::new(),
            frame_refused: None,
            input_runs: 0,
            opened_tick: tick,
        };
        if kind == BalloonKind::Balloon {
            self.build_frames(&mut balloon);
            let (options, end) = read_options(stream, after, usize::from(count));
            balloon.halfwords = u32::try_from(end.saturating_sub(after) / 2).unwrap_or(u32::MAX);
            for (frame, text) in balloon.frames.iter_mut().zip(options) {
                frame.text = text;
            }
            balloon.open_clock = OPEN_FRAMES;
        }
        self.opened = self.opened.saturating_add(1);
        self.live = Some(balloon);
    }

    fn build_frames(&mut self, balloon: &mut Balloon) {
        let count = balloon.count();
        if !(MIN_BALLOON_OPTIONS..=MAX_BALLOON_OPTIONS).contains(&count) {
            balloon.frame_refused = Some(count);
            return;
        }
        for index in 0..count {
            let anchor = balloon_position(count, index, 0, balloon.mirror).unwrap_or([0, 0]);
            let mut sequence = paf::Sequence::new(
                paf::SLOT_TALK,
                paf::MEMBER_BALLOON_FRAME,
                SEED_ATTRIBUTE,
                FRAME_Z_BASE,
            );
            sequence.set_offset(anchor);

            sequence.change_frame(OPTION_STAGGER_FRAMES * f32::from(index));
            sequence.colour = Some(if index == 0 {
                SELECTED_FRAME_COLOUR
            } else {
                UNSELECTED_FRAME_COLOUR
            });
            balloon.frames.push(BalloonFrame {
                depth: index,
                anchor,
                sequence,
                jitter: [0.0, 0.0],
                jitter_step: [0, 0],
                jitter_counter: 0,
                jitter_period: 0,
                text: 0..0,
                text_colour: if index == 0 {
                    SELECTED_TEXT_COLOUR
                } else {
                    UNSELECTED_TEXT_COLOUR
                },
            });
        }
        for index in 0..2u8 {
            let mut sequence = paf::Sequence::new(
                paf::SLOT_TALK,
                paf::MEMBER_BALLOON_DECORATION,
                SEED_ATTRIBUTE,
                DECORATION_Z_BASE + u32::from(index),
            );
            sequence.change_frame(DECORATION_STAGGER_FRAMES * f32::from(index));
            balloon.decorations.push(BalloonDecoration {
                travel: DECORATION_START_CLOCKS[usize::from(index)],
                sequence,
                position: [0, 0],
                scale: DECORATION_SCALE_BASE,
                colour: 0x0080_8080,
            });
        }

        active_balloon_change(balloon, 0, true);

        self.balloon_two_move(balloon, 0.0);
    }

    pub fn run(
        &mut self,
        sync: f32,
        input: Option<crate::message::WindowInput>,
        auto_confirm: Option<u32>,
    ) -> Option<BalloonStep> {
        self.run_to(sync, input, auto_confirm, None)
    }

    pub fn run_to(
        &mut self,
        sync: f32,
        input: Option<crate::message::WindowInput>,
        auto_confirm: Option<u32>,
        auto_row: Option<u32>,
    ) -> Option<BalloonStep> {
        self.run_with_pad(sync, input, (0, 0), auto_confirm, auto_row)
    }

    /// `pad` is the Run's real (new-press, repeat) pair. `_CbWaitSelect`
    /// (USA2F20B0) and `_CbWaitSelect2` (2F1CD0) read those words themselves,
    /// so a direction, Circle and Cross of one Run all act in it. `input`
    /// stays for the queued and policy press.
    pub fn run_with_pad(
        &mut self,
        sync: f32,
        input: Option<crate::message::WindowInput>,
        pad: (u16, u16),
        auto_confirm: Option<u32>,
        auto_row: Option<u32>,
    ) -> Option<BalloonStep> {
        let mut balloon = self.live.take()?;
        // _CbWaitSelect2 USA2F1E88..2F1EAC: while the open clock runs the
        // repeat argument and both latches are zero.
        let (pressed, repeated) = if balloon.accepting_input() {
            pad
        } else {
            (0, 0)
        };

        balloon.cursor_animation_elapsed = balloon.elapsed;
        advance_sequences(&mut balloon, sync);

        if balloon.cursor_runs_left != 0 {
            for axis in 0..2 {
                balloon.cursor_position[axis] += balloon.cursor_step[axis];
            }
            balloon.cursor_runs_left -= 1;
            if balloon.cursor_runs_left == 0 {
                balloon.cursor_position = balloon.cursor_target;
            }
        }
        let mut input = input;
        if input.is_some() {
            self.inputs_consumed = self.inputs_consumed.saturating_add(1);
        }

        if balloon.accepting_input() {
            balloon.input_runs = balloon.input_runs.saturating_add(1);
        }
        if input.is_none()
            && let Some(after) = auto_confirm
            && balloon.accepting_input()
            && balloon.input_runs > after
        {
            let target = auto_row
                .and_then(|row| i32::try_from(row).ok())
                .unwrap_or(0);
            input = Some(
                if balloon.cursor != target && target < i32::from(balloon.count()) {
                    crate::message::WindowInput::Down
                } else {
                    self.auto_confirms = self.auto_confirms.saturating_add(1);
                    crate::message::WindowInput::Confirm
                },
            );
        }

        if balloon.timer != f32::MAX {
            balloon.timer -= sync;
        }
        balloon.elapsed += sync;
        let count = i32::from(balloon.count());
        // CTalk::SelectionCursorMove USA2F08E8..2F0958: Up, else Down, from
        // the repeat word alone (a3, Radi+0x54C).
        let up = input == Some(crate::message::WindowInput::Up) || repeated & crate::pad::UP != 0;
        let down = !up
            && (input == Some(crate::message::WindowInput::Down)
                || repeated & crate::pad::DOWN != 0);
        let moved = if up && count > 0 {
            balloon.cursor -= 1;
            if balloon.cursor < 0 {
                balloon.cursor += count;
            }
            self.se.push(BalloonSe {
                bank: 0,
                id: 0,
                reason: BalloonSeReason::Move,
                call_site: 0x0031_5360,
            });
            true
        } else if down && count > 0 {
            balloon.cursor += 1;
            if balloon.cursor >= count {
                balloon.cursor -= count;
            }
            self.se.push(BalloonSe {
                bank: 0,
                id: 0,
                reason: BalloonSeReason::Move,
                call_site: 0x0031_53C0,
            });
            true
        } else {
            false
        };
        if moved {
            self.moves = self.moves.saturating_add(1);
            if balloon.kind == BalloonKind::Balloon {
                let target = balloon.cursor.max(0) as u8;
                active_balloon_change(&mut balloon, target, false);
            } else if let Some(point) = usize::try_from(balloon.cursor)
                .ok()
                .and_then(|index| balloon.points.get(index))
            {
                balloon.cursor_target = [f32::from(point[0]) - 20.0, f32::from(point[1])];
                for axis in 0..2 {
                    balloon.cursor_step[axis] = (balloon.cursor_target[axis]
                        - balloon.cursor_position[axis])
                        / f32::from(CURSOR_TARGET_FRAMES);
                }
                balloon.cursor_runs_left = CURSOR_TARGET_FRAMES;
            }
        }

        if balloon.kind == BalloonKind::Balloon {
            self.balloon_sprt_reset(&mut balloon);
        }

        // After the move, in the same call: Circle on the new-press latch
        // (USA2F1EFC..2F1F04, cancellable choices only), then Cross
        // (2F1F40..2F1F48, 2F2420..2F2428).
        let mut circle =
            input == Some(crate::message::WindowInput::Cancel) || pressed & crate::pad::CIRCLE != 0;
        let mut cross =
            input == Some(crate::message::WindowInput::Confirm) || pressed & crate::pad::CROSS != 0;
        if balloon.kind == BalloonKind::Balloon && balloon.open_clock > 0.0 {
            balloon.open_clock -= sync;
            circle = false;
            cross = false;
        }

        let mut cancelled = false;
        if balloon.kind == BalloonKind::Balloon && balloon.cancel_allowed() && circle {
            balloon.timer = 0.0;
            cancelled = true;
            self.se.push(BalloonSe {
                bank: 0,
                id: 2,
                reason: BalloonSeReason::Cancel,
                call_site: 0x0031_6B98,
            });
        }

        let expired = balloon.timer <= 0.0;
        if !cross && !expired {
            if balloon.kind == BalloonKind::Balloon {
                self.balloon_two_move(&mut balloon, sync);
            }
            self.live = Some(balloon);
            return Some(BalloonStep::Waiting);
        }

        let outcome = if expired {
            balloon.cursor = 0;
            if cancelled {
                self.cancelled = self.cancelled.saturating_add(1);
                BalloonOutcome::Cancelled
            } else {
                self.timed_out = self.timed_out.saturating_add(1);
                BalloonOutcome::TimedOut
            }
        } else {
            balloon.cursor += 1;
            if balloon.kind == BalloonKind::Balloon {
                self.se.push(BalloonSe {
                    bank: 0,
                    id: 1,
                    reason: BalloonSeReason::Confirm,
                    call_site: 0x0031_6C18,
                });
            }
            self.confirmed = self.confirmed.saturating_add(1);
            BalloonOutcome::Confirmed
        };
        self.answer = balloon.cursor;
        self.answer_elapsed = balloon.elapsed;
        let skip = if balloon.kind == BalloonKind::Balloon {
            balloon.halfwords
        } else {
            0
        };
        Some(BalloonStep::Closed {
            outcome,
            answer: balloon.cursor,
            skip_halfwords: skip,
        })
    }

    fn balloon_sprt_reset(&mut self, balloon: &mut Balloon) {
        let cursor = balloon.cursor.clamp(0, i32::from(balloon.count())) as u8;
        for (index, frame) in balloon.frames.iter_mut().enumerate() {
            frame.text_colour = if u8::try_from(index).is_ok_and(|i| i == cursor) {
                SELECTED_TEXT_COLOUR
            } else {
                UNSELECTED_TEXT_COLOUR
            };
            let previous = [frame.jitter[0] as i32, frame.jitter[1] as i32];
            frame.jitter_counter = frame.jitter_counter.wrapping_add(1);
            if frame.jitter_counter >= frame.jitter_period {
                for axis in 0..2 {
                    let draw = self.random_range(-JITTER_RANGE, JITTER_RANGE);
                    let step = draw as f32 / JITTER_DIVISOR;
                    frame.jitter[axis] = (frame.jitter[axis] + step) % JITTER_MODULUS;
                }
                frame.jitter_counter = 0;
                frame.jitter_period = u8::try_from(
                    self.random_range(JITTER_PERIOD.0, JITTER_PERIOD.1)
                        .clamp(0, 255),
                )
                .unwrap_or(10);
            }
            frame.jitter_step = [
                frame.jitter[0] as i32 - previous[0],
                frame.jitter[1] as i32 - previous[1],
            ];
        }
    }

    fn balloon_two_move(&mut self, balloon: &mut Balloon, sync: f32) {
        let count = balloon.count();
        let active = balloon.active;
        let mut finished = false;
        for decoration in &mut balloon.decorations {
            let from = balloon_position(count, active, 1, balloon.mirror).unwrap_or([0, 0]);
            let to = balloon_position(count, active, 2, balloon.mirror).unwrap_or([0, 0]);
            let travel = decoration.travel;
            let ratio = travel / DECORATION_SPAN;
            decoration.position = [
                (f32::from(from[0]) + ratio * (f32::from(to[0]) - f32::from(from[0]))) as i16,
                (f32::from(from[1]) + ratio * (f32::from(to[1]) - f32::from(from[1]))) as i16,
            ];
            decoration.scale = DECORATION_SCALE_BASE + DECORATION_SCALE_GAIN * ratio;
            let alpha = (DECORATION_ALPHA_MAX * ratio) as u32 & 0xFF;
            decoration.colour = (alpha << 24) | 0x0080_8080;
            decoration.sequence.set_offset(decoration.position);
            decoration.sequence.colour = Some(decoration.colour);
            let next = travel + DECORATION_STEP * sync;
            decoration.travel = next;
            if next >= DECORATION_SPAN {
                finished = true;
            }
        }
        if finished && balloon.decorations.len() == 2 {
            let second = balloon.decorations[1].travel;
            balloon.decorations[0].travel = second;
            balloon.decorations[1].travel = 0.0;
        }
    }

    fn random_range(&mut self, low: i32, high: i32) -> i32 {
        if low == high {
            return low;
        }
        let span = (high - low).unsigned_abs();
        let random = self
            .random
            .get_or_insert_with(|| crate::rng::EngineRandom::from_seed(0));
        low + (random.draw() % span) as i32
    }

    /// The publication.
    #[must_use]
    pub fn publish(&self) -> BalloonSnapshot {
        BalloonSnapshot {
            answer: self.answer,
            elapsed: self.answer_elapsed,
            live: self.live.as_ref().map(|balloon| LiveBalloonSnapshot {
                kind: balloon.kind,
                dispatch: balloon.kind.dispatch(),
                record_offset: balloon.record_offset,
                count: balloon.count(),
                cancel_allowed: balloon.cancel_allowed(),
                cursor: balloon.cursor,
                timer: balloon.timer,
                elapsed: balloon.elapsed,
                open_clock: balloon.open_clock,
                waits_forever: balloon.waits_forever(),
                accepting_input: balloon.accepting_input(),
                mirror: balloon.mirror,
                halfwords: balloon.halfwords,
                frame_refused: balloon.frame_refused,
                frames: balloon
                    .frames
                    .iter()
                    .map(|frame| BalloonFrameSnapshot {
                        depth: frame.depth,
                        anchor: frame.anchor,
                        text_colour: frame.text_colour,
                        jitter: frame.jitter,
                        text: [frame.text.start, frame.text.end],
                        sequence: (&frame.sequence).into(),
                    })
                    .collect(),
                decorations: balloon
                    .decorations
                    .iter()
                    .map(|decoration| BalloonDecorationSnapshot {
                        travel: decoration.travel,
                        position: decoration.position,
                        scale: decoration.scale,
                        colour: decoration.colour,
                        sequence: (&decoration.sequence).into(),
                    })
                    .collect(),
                points: balloon.points.clone(),
                cursor_position: balloon.cursor_position,
                cursor_animation_elapsed: balloon.cursor_animation_elapsed,
            }),
            opened: self.opened,
            confirmed: self.confirmed,
            cancelled: self.cancelled,
            timed_out: self.timed_out,
            auto_confirms: self.auto_confirms,
            moves: self.moves,
            inputs_consumed: self.inputs_consumed,
        }
    }
}

pub fn advance_sequences(balloon: &mut Balloon, sync: f32) {
    for frame in &mut balloon.frames {
        frame.sequence.run(sync, 0.0);
    }
    for decoration in &mut balloon.decorations {
        decoration.sequence.run(sync, 0.0);
    }
}

pub fn active_balloon_change(balloon: &mut Balloon, index: u8, force: bool) {
    let count = usize::from(balloon.count());
    if count == 0 || balloon.frames.is_empty() {
        return;
    }
    if force {
        let mut rank = 1u8;
        for (position, frame) in balloon.frames.iter_mut().enumerate() {
            if u8::try_from(position).is_ok_and(|p| p == index) {
                frame.depth = 0;
                frame.sequence.colour = Some(SELECTED_FRAME_COLOUR);
            } else {
                frame.depth = rank;
                rank = rank.saturating_add(1);
                frame.sequence.colour = Some(UNSELECTED_FRAME_COLOUR);
            }
        }
    } else {
        let previous = usize::from(balloon.active);
        if let Some(frame) = balloon.frames.get_mut(previous) {
            frame.sequence.colour = Some(UNSELECTED_FRAME_COLOUR);
        }
        balloon.active = index;
        let target = balloon
            .frames
            .get(usize::from(index))
            .map_or(0, |frame| frame.depth);
        for frame in &mut balloon.frames {
            if frame.depth < target {
                frame.depth = frame.depth.saturating_add(1);
            }
        }
        if let Some(frame) = balloon.frames.get_mut(usize::from(index)) {
            frame.depth = 0;
            frame.sequence.colour = Some(SELECTED_FRAME_COLOUR);
        }
    }
    balloon.active = index;

    for frame in &mut balloon.frames {
        frame.sequence.depth = frame.text_depth_offset();
    }
}

#[must_use]
pub fn read_options(stream: &[u8], from: usize, count: usize) -> (Vec<Range<usize>>, usize) {
    let mut out = Vec::new();
    let mut pos = from;
    for _ in 0..count.min(MAX_OPTIONS) {
        let start = pos;
        loop {
            let Some(&low) = stream.get(pos) else {
                out.push(start..pos);
                return (out, pos);
            };
            if low >= super::tokens::RECORD_LOW_BYTE_MAX {
                pos += 2;
                continue;
            }
            let Some(&second) = stream.get(pos + 1) else {
                out.push(start..pos);
                return (out, pos);
            };
            let size = 2 + usize::from((second >> 4) & 0x0F) * 2;
            let end = pos + size;
            if low == 0 {
                out.push(start..pos);
                pos = end;
                break;
            }
            pos = end;
        }
    }
    (out, pos)
}

pub const NEWLINE_SUFFIX: [u8; 6] = [0x04, 0x21, 0x00, 0x00, 0xEC, 0xFF];

pub const OPTION_TERMINATOR: [u8; 2] = [0x00, 0x00];

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OptionStream {
    pub bytes: Vec<u8>,

    pub dropped: Vec<(usize, u8, u8)>,
    /// `0A` records copied, each of which grew a [`NEWLINE_SUFFIX`].
    pub newlines: usize,
    /// `0F x6` records still lacking a resolved source name.
    pub proper_nouns: usize,
}

#[must_use]
pub fn copy_option(stream: &[u8], range: &Range<usize>) -> OptionStream {
    copy_option_with_proper(stream, range, &std::collections::BTreeMap::new())
}

/// Copy an option using the proper-noun words resolved from the live session.
#[must_use]
pub fn copy_option_with_proper(
    stream: &[u8],
    range: &Range<usize>,
    proper: &std::collections::BTreeMap<usize, Vec<u16>>,
) -> OptionStream {
    let mut out = OptionStream::default();
    let mut pos = range.start;
    while pos < range.end {
        let Some(&low) = stream.get(pos) else {
            break;
        };
        if low >= super::tokens::RECORD_LOW_BYTE_MAX {
            if let Some(word) = stream.get(pos..pos + 2) {
                out.bytes.extend_from_slice(word);
            }
            pos += 2;
            continue;
        }
        let Some(&second) = stream.get(pos + 1) else {
            break;
        };
        let size = 2 + usize::from((second >> 4) & 0x0F) * 2;
        let Some(record) = stream.get(pos..pos + size) else {
            break;
        };
        match low {
            0 => break,
            1 => out.bytes.extend_from_slice(record),
            10 => {
                out.bytes.extend_from_slice(record);
                out.bytes.extend_from_slice(&NEWLINE_SUFFIX);
                out.newlines += 1;
            }
            15 if second & 0x0F == 6 => {
                if let Some(words) = proper.get(&pos) {
                    for word in words {
                        out.bytes.extend_from_slice(&word.to_le_bytes());
                    }
                } else {
                    out.bytes.extend_from_slice(record);
                    out.proper_nouns += 1;
                }
            }
            _ => out.dropped.push((pos, low, second)),
        }
        pos += size;
    }
    out.bytes.extend_from_slice(&OPTION_TERMINATOR);
    out
}

pub const SEED_ATTRIBUTE: u32 = 0x5000_0000;

pub fn recolour_page(page: &mut super::layout::LaidPage, colour: u32) {
    for line in &mut page.lines {
        for glyph in &mut line.glyphs {
            glyph.colour = colour;
        }
    }
    page.style.colour = colour;
}

#[must_use]
pub fn option_text_height(page: &super::layout::LaidPage, origin_y: i32) -> i32 {
    let last = page
        .lines
        .iter()
        .filter(|line| !line.ruby)
        .map(|line| line.y)
        .max()
        .unwrap_or(origin_y);
    last - origin_y + super::layout::line_height(page.style.dimensions)
}

/// One published live bubble.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BalloonFrameSnapshot {
    pub depth: u8,
    pub anchor: [i16; 2],
    pub text_colour: u32,
    pub jitter: [f32; 2],
    pub text: [usize; 2],
    pub sequence: paf::SequenceSnapshot,
}

/// One published decoration.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BalloonDecorationSnapshot {
    pub travel: f32,
    pub position: [i16; 2],
    pub scale: f32,
    pub colour: u32,
    pub sequence: paf::SequenceSnapshot,
}

/// A published live choice.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveBalloonSnapshot {
    pub kind: BalloonKind,
    pub dispatch: u8,
    pub record_offset: usize,
    pub count: u8,
    pub cancel_allowed: bool,
    pub cursor: i32,
    pub timer: f32,
    pub elapsed: f32,
    pub open_clock: f32,
    pub waits_forever: bool,
    pub accepting_input: bool,
    pub mirror: u8,
    pub halfwords: u32,
    pub frame_refused: Option<u8>,
    pub frames: Vec<BalloonFrameSnapshot>,
    pub decorations: Vec<BalloonDecorationSnapshot>,
    pub points: Vec<[i16; 2]>,
    pub cursor_position: [f32; 2],
    pub cursor_animation_elapsed: f32,
}

/// The whole selection publication.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BalloonSnapshot {
    pub answer: i32,

    pub elapsed: f32,
    pub live: Option<LiveBalloonSnapshot>,
    pub opened: u64,
    pub confirmed: u64,
    pub cancelled: u64,
    pub timed_out: u64,
    pub auto_confirms: u64,
    pub moves: u64,
    pub inputs_consumed: u64,
}

#[cfg(test)]
#[path = "../../tests/unit/message/balloon/tests.rs"]
mod tests;
