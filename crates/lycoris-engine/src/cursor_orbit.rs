const SLOTS: usize = 20;
const NEW_ALPHA: u8 = 0x26;

/// EE `cvt.w.s` truncates a finite float to signed32 before the cursor stores
/// its low signed halfword. Nonfinite geometry has no qualified native owner.
pub fn native_cursor_halfword(value: f32) -> Option<i16> {
    value.is_finite().then(|| value as i32 as i16)
}

pub fn native_cursor_position(position: [f32; 2]) -> Option<[i16; 2]> {
    Some([
        native_cursor_halfword(position[0])?,
        native_cursor_halfword(position[1])?,
    ])
}

/// USA31EDC0 rekeys target/current at the remaining duration, then 31EE34
/// subtracts sync before evaluating the two zero-tangent controllers.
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

    /// 2FD290: subtract two from each start alpha, propagate it to the
    /// previous endpoint, and erase at most one fully expired oldest quad.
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

    /// 2FD370: head==tail denotes empty, leaving at most nineteen active
    /// slots. Overflow erases the oldest point before appending. The new
    /// point is a degenerate quad until the next point supplies its endpoint.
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
        // Native 2FD784..7A4 rewrites start colour and all four positions,
        // but preserves this slot's old endpoint alpha. Usually it is zero;
        // after overflow it can affect how long a resting point is retained.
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
    /// 319550: decay before sampling. The first sample waits for a valid stop
    /// and initializes only the remembered coordinate. Hidden presentation
    /// does not reset this owner; deletion/recreation constructs a new one.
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

/// Retained float coordinates and controllers shared by ordinary Camp cursors.
/// USA31F970 keys target at time zero and current position at the remaining
/// duration. Run31ED54..31EEB8 retargets a moving stop before decrementing that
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
    }
}

#[cfg(test)]
#[path = "../tests/unit/cursor_orbit/tests.rs"]
mod tests;
