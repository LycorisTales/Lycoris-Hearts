const SLOTS: usize = 20;
const NEW_ALPHA: u8 = 0x26;

/// EE `cvt.w.s` truncates a finite float to signed32 before the cursor stores
/// its low signed halfword. Nonfinite geometry has no defined result.
pub fn native_cursor_halfword(value: f32) -> Option<i16> {
    value.is_finite().then(|| value as i32 as i16)
}

pub fn native_cursor_position(position: [f32; 2]) -> Option<[i16; 2]> {
    Some([
        native_cursor_halfword(position[0])?,
        native_cursor_halfword(position[1])?,
    ])
}

/// Rekeys target/current at the remaining duration, then subtracts sync
/// before evaluating the two zero-tangent controllers.
pub fn moving_position(current: [f32; 2], target: [f32; 2], remaining: f32, sync: f32) -> [f32; 2] {
    if remaining <= 0.0 {
        return target;
    }
    let t = (remaining - sync.max(0.0)).max(0.0) / remaining;
    let eased = t * t * (3.0 - 2.0 * t);
    std::array::from_fn(|axis| target[axis] + (current[axis] - target[axis]) * eased)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OrbitSegment {
    pub from: [i16; 2],
    pub to: [i16; 2],
    pub from_alpha: u8,
    pub to_alpha: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CursorOrbit {
    segments: [OrbitSegment; SLOTS],
    head: u8,
    tail: u8,
}

impl CursorOrbit {
    pub const EMPTY: Self = Self {
        segments: [OrbitSegment {
            from: [0; 2],
            to: [0; 2],
            from_alpha: 0,
            to_alpha: 0,
        }; SLOTS],
        head: 0,
        tail: 0,
    };
    pub fn is_empty(&self) -> bool {
        self.head == self.tail
    }

    pub fn segments(&self) -> impl Iterator<Item = &OrbitSegment> {
        let head = usize::from(self.head);
        let count = (usize::from(self.tail) + SLOTS - head) % SLOTS;
        (0..count).map(move |index| &self.segments[(head + index) % SLOTS])
    }

    fn erase_top(&mut self) {
        if !self.is_empty() {
            self.head = (self.head + 1) % SLOTS as u8;
        }
    }

    /// Subtracts two from each start alpha, propagates it to the previous
    /// endpoint, and erases at most one fully expired oldest quad.
    pub fn decay(&mut self) {
        let mut at = self.head;
        let mut previous: Option<usize> = None;
        while at != self.tail {
            let alpha = self.segments[usize::from(at)].from_alpha.saturating_sub(2);
            self.segments[usize::from(at)].from_alpha = alpha;
            if let Some(index) = previous {
                self.segments[index].to_alpha = alpha;
            }
            previous = Some(usize::from(at));
            at = (at + 1) % SLOTS as u8;
        }
        if !self.is_empty() {
            let first = &self.segments[usize::from(self.head)];
            if first.from_alpha == 0 && first.to_alpha == 0 {
                self.erase_top();
            }
        }
    }

    /// head==tail denotes empty, leaving at most nineteen active slots.
    /// Overflow erases the oldest point before appending. The new point is a
    /// degenerate quad until the next point supplies its endpoint.
    pub fn set_point(&mut self, position: [i16; 2]) {
        let next = (self.tail + 1) % SLOTS as u8;
        if next == self.head {
            self.erase_top();
        }
        if !self.is_empty() {
            let previous = (usize::from(self.tail) + SLOTS - 1) % SLOTS;
            self.segments[previous].to = position;
            self.segments[previous].to_alpha = NEW_ALPHA;
        }
        let segment = &mut self.segments[usize::from(self.tail)];
        segment.from = position;
        segment.to = position;
        segment.from_alpha = NEW_ALPHA;
        // The start colour and all four positions are rewritten, but this
        // slot's old endpoint alpha is kept. Usually it is zero; after
        // overflow it can affect how long a resting point is retained.
        self.tail = next;
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.head));
        fold(u32::from(self.tail));
        // Inactive endpoint alpha survives reuse, so fold all allocated slots.
        for segment in &self.segments {
            for value in segment.from.into_iter().chain(segment.to) {
                fold(value as u16 as u32);
            }
            fold(u32::from(segment.from_alpha));
            fold(u32::from(segment.to_alpha));
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampOrbit {
    pub orbit: CursorOrbit,
    previous: Option<[i16; 2]>,
}

impl CampOrbit {
    pub const EMPTY: Self = Self {
        orbit: CursorOrbit::EMPTY,
        previous: None,
    };
    /// Decays before sampling. The first sample waits for a valid stop and
    /// initializes only the remembered coordinate. Hidden presentation does not
    /// reset this owner; deletion/recreation constructs a new one.
    pub fn run(&mut self, position: Option<[f32; 2]>, has_stop: bool) {
        let point = match position {
            Some(position) => match native_cursor_position(position) {
                Some(point) => Some(point),
                None => return,
            },
            None => None,
        };
        self.orbit.decay();
        let Some(point) = point else { return };
        match self.previous {
            None if has_stop => self.previous = Some(point),
            Some(previous) => {
                if previous != point || self.orbit.is_empty() {
                    self.orbit.set_point(point);
                    self.previous = Some(point);
                }
            }
            None => {}
        }
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.previous.is_some()));
        if let Some(point) = self.previous {
            for value in point {
                fold(value as u16 as u32);
            }
        }
        self.orbit.fold_digest(fold);
    }
}

/// The PAF a field window's cursor plays on its hand when it is made.
pub const CARD_CURSOR_SETUP_PAF: u16 = 2;
/// The PAF it plays on its hand each time its manager deletes it.
pub const CARD_CURSOR_DELETE_PAF: u16 = 0x168;

/// A field window cursor's own animations on its hand. Deleting the cursor
/// does not remove it: it plays the delete PAF, which waits behind anything
/// of the cursor still moving, and the cursor lives on until its manager ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CursorHand {
    plays: crate::message::camp_windows::CampPafQueue,
    /// Delete plays waiting in the play ring.
    waiting: u8,
    /// Delete plays started, the current one included.
    fades: u8,
    /// The manager's calls this hand has taken.
    taken: CursorCalls,
    /// The windows that held the cursor's point are gone: only the hand is
    /// drawn, where it stands.
    alone: bool,
}

/// A field window manager's calls on its cursor: how many cursors it has
/// made, and how many times it has deleted the current one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CursorCalls {
    pub made: u16,
    pub deletes: u8,
}

impl CursorCalls {
    /// No cursor made yet.
    pub const NONE: Self = Self {
        made: 0,
        deletes: 0,
    };

    /// A new cursor replaces the old one.
    pub fn create(&mut self) {
        self.made = self.made.wrapping_add(1);
        self.deletes = 0;
    }

    /// Deleting does nothing while there is no cursor.
    pub fn delete(&mut self) {
        if self.made != 0 {
            self.deletes = self.deletes.saturating_add(1);
        }
    }
}

impl CursorHand {
    /// The `made`th cursor: its setup plays at once.
    #[must_use]
    pub fn created(made: u16) -> Self {
        let mut hand = Self {
            taken: CursorCalls { made, deletes: 0 },
            ..Self::default()
        };
        hand.plays.play(CARD_CURSOR_SETUP_PAF, false, false);
        hand
    }

    pub fn advance(&mut self, sync: f32) {
        self.plays.advance(sync.max(0.0));
    }

    /// Whether the play last started still moves.
    #[must_use]
    pub fn moving(&self, duration: impl Fn(u16) -> Option<u16>) -> bool {
        self.plays.moving(duration)
    }

    /// The manager's delete: the delete PAF, allowed to wait.
    pub fn delete(&mut self, duration: impl Fn(u16) -> Option<u16>) {
        let moving = self.moving(duration);
        let ring = crate::message::camp_windows::CAMP_PAF_QUEUE_LEN - 1;
        if (moving || self.waiting > 0) && self.waiting < ring {
            self.waiting += 1;
        } else {
            self.fades = self.fades.saturating_add(1);
        }
        self.plays.play(CARD_CURSOR_DELETE_PAF, true, moving);
    }

    /// The cursor window's Run: with nothing moving, the oldest waiting
    /// delete starts.
    pub fn run(&mut self, duration: impl Fn(u16) -> Option<u16>) {
        let moving = self.moving(duration);
        if !moving && self.waiting > 0 {
            self.waiting -= 1;
            self.fades = self.fades.saturating_add(1);
        }
        self.plays.run(moving);
    }

    /// The delete plays on the hand: how many ran to their end before the
    /// current one, and the current one's clock.
    #[must_use]
    pub fn fade(&self) -> Option<(u8, f32)> {
        match self.plays.started() {
            Some((CARD_CURSOR_DELETE_PAF, clock)) if self.fades > 0 => {
                Some((self.fades - 1, clock))
            }
            _ => None,
        }
    }

    /// The manager has deleted the cursor at least once.
    #[must_use]
    pub fn deleted(&self) -> bool {
        self.fades > 0 || self.waiting > 0
    }

    /// The manager's calls already taken.
    #[must_use]
    pub fn taken(&self) -> CursorCalls {
        self.taken
    }

    #[must_use]
    pub fn alone(&self) -> bool {
        self.alone
    }

    pub fn set_alone(&mut self, alone: bool) {
        self.alone = alone;
    }

    /// One Run: the manager's new deletions of this cursor, then the cursor
    /// window's own Run.
    pub fn run_calls(
        &mut self,
        calls: CursorCalls,
        sync: f32,
        duration: impl Fn(u16) -> Option<u16> + Copy,
    ) {
        self.advance(sync);
        while self.taken.deletes < calls.deletes {
            self.taken.deletes += 1;
            self.delete(duration);
        }
        self.run(duration);
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        match self.plays.started() {
            Some((id, clock)) => {
                fold(u32::from(id));
                fold(clock.to_bits());
            }
            None => fold(u32::MAX),
        }
        fold(u32::from(self.waiting));
        fold(u32::from(self.fades));
        fold(u32::from(self.taken.made));
        fold(u32::from(self.taken.deletes));
        fold(u32::from(self.alone));
    }
}

/// Retained float coordinates and controllers shared by ordinary camp cursors.
/// The target is keyed at time zero and the current position at the remaining
/// duration. Each frame retargets a moving stop before decrementing that
/// duration; it does not reconstruct the departure object on a later picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampCursor {
    pub orbit: CampOrbit,
    position_bits: Option<[u32; 2]>,
    stop: Option<u32>,
    remaining_bits: u32,
    line_clock_bits: u32,
    scrolling: bool,
    /// A field window cursor's own hand animations; untouched elsewhere.
    pub hand: CursorHand,
}

impl CampCursor {
    pub fn position(&self) -> Option<[f32; 2]> {
        self.position_bits
            .map(|position| position.map(f32::from_bits))
    }
    pub fn draw_position(&self) -> Option<[i16; 2]> {
        self.position().and_then(native_cursor_position)
    }
    pub fn moving(&self) -> bool {
        f32::from_bits(self.remaining_bits) > 0.0
    }
    /// The cursor has a current point.
    #[must_use]
    pub fn has_stop(&self) -> bool {
        self.stop.is_some()
    }
    pub fn line_clock(&self) -> f32 {
        f32::from_bits(self.line_clock_bits)
    }

    pub fn run(&mut self, stop: Option<(u32, [f32; 2])>, sync: f32) {
        self.run_scrolling(stop, sync, false);
    }

    pub fn run_scrolling(&mut self, stop: Option<(u32, [f32; 2])>, sync: f32, scrolling: bool) {
        if !sync.is_finite()
            || stop.is_some_and(|(_, position)| native_cursor_position(position).is_none())
            || self
                .position()
                .is_some_and(|position| native_cursor_position(position).is_none())
            || !f32::from_bits(self.remaining_bits).is_finite()
            || !self.line_clock().is_finite()
        {
            return;
        }
        let mut next = *self;
        next.run_admitted(stop, sync, scrolling);
        if next
            .position()
            .is_none_or(|position| native_cursor_position(position).is_some())
            && f32::from_bits(next.remaining_bits).is_finite()
            && next.line_clock().is_finite()
        {
            *self = next;
        }
    }

    fn run_admitted(&mut self, stop: Option<(u32, [f32; 2])>, sync: f32, scrolling: bool) {
        let was_scrolling = self.scrolling;
        self.scrolling = scrolling && self.stop.is_some() && stop.is_some();
        if self.scrolling {
            self.line_clock_bits = (self.line_clock() + sync.max(0.0)).to_bits();
            self.orbit.run(self.position(), true);
            return;
        }
        if was_scrolling {
            self.stop = stop.map(|(key, _)| key);
        }
        if let Some((key, target)) = stop {
            let step = sync.max(0.0);
            if self.position_bits.is_none() {
                self.position_bits = Some(target.map(f32::to_bits));
                self.stop = Some(key);
            } else if self.stop != Some(key) {
                // Direction callbacks/child transitions occur after cursor Run.
                // The initiating frame retains the actual old coordinates.
                self.stop = Some(key);
                self.remaining_bits = 6.0f32.to_bits();
                self.line_clock_bits = 0;
            } else {
                let remaining = f32::from_bits(self.remaining_bits);
                let next = (remaining - step).max(0.0);
                let current = self.position().unwrap();
                let position = moving_position(current, target, remaining, step);
                self.position_bits = Some(position.map(f32::to_bits));
                self.remaining_bits = next.to_bits();
                self.line_clock_bits = if next > 0.0 {
                    0
                } else {
                    (self.line_clock() + step).to_bits()
                };
            }
        } else {
            self.stop = None;
            self.remaining_bits = 0;
            self.line_clock_bits = 0;
        }
        self.orbit.run(self.position(), self.stop.is_some());
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.position_bits.is_some()));
        if let Some(position) = self.position_bits {
            for value in position {
                fold(value);
            }
        }
        fold(self.stop.unwrap_or(u32::MAX));
        fold(self.remaining_bits);
        fold(self.line_clock_bits);
        fold(u32::from(self.scrolling));
        self.orbit.fold_digest(fold);
        if self.hand != CursorHand::default() {
            self.hand.fold_digest(fold);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/cursor_orbit/tests.rs"]
mod tests;
