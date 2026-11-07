//! The existing native Csd integer level ramp, shared below audio/source work.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RampState {
    Idle,
    Running,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LevelRampSnapshot {
    pub trigger: bool,
    pub active: bool,
    pub current: i16,
    pub start: i16,
    pub target: i16,
    pub elapsed: u16,
    pub duration: u16,
    pub delta: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LevelRamp {
    state: LevelRampSnapshot,
}

impl LevelRamp {
    /// Field order intentionally matches audio's existing physical future fold.
    pub fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        for value in [
            u32::from(self.state.trigger),
            u32::from(self.state.active),
            self.state.current as u32,
            self.state.start as u32,
            self.state.target as u32,
            u32::from(self.state.elapsed),
            u32::from(self.state.duration),
            self.state.delta as u32,
        ] {
            word(value);
        }
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        self.fold_future(word);
    }
    pub fn snapshot(&self) -> LevelRampSnapshot {
        self.state
    }
    pub fn from_snapshot(state: LevelRampSnapshot) -> Self {
        Self { state }
    }
    pub fn restore(&mut self, state: LevelRampSnapshot) {
        self.state = state;
    }
    #[must_use]
    pub fn settled(value: i16) -> Self {
        Self {
            state: LevelRampSnapshot {
                current: value,
                start: value,
                target: value,
                ..LevelRampSnapshot::default()
            },
        }
    }
    pub fn to(&mut self, target: i16, duration: u16) {
        self.state.target = target;
        self.state.duration = duration;
        self.state.trigger = true;
    }
    #[must_use]
    pub fn current(&self) -> i16 {
        self.state.current
    }
    #[must_use]
    pub fn target(&self) -> i16 {
        self.state.target
    }
    #[must_use]
    pub fn running(&self) -> bool {
        self.state.active || self.state.trigger
    }

    pub fn step(&mut self) -> RampState {
        if self.state.trigger {
            self.state.trigger = false;
            self.state.active = true;
            self.state.start = self.state.current;
            self.state.delta = self.state.target.wrapping_sub(self.state.start);
            self.state.elapsed = 0;
        }
        if !self.state.active {
            return RampState::Idle;
        }
        if self.state.duration != 0 {
            self.state.elapsed = self.state.elapsed.wrapping_add(1);
            let elapsed = i32::from(self.state.elapsed as i16);
            let duration = i32::from(self.state.duration as i16);
            let walked = if duration == 0 {
                0
            } else {
                (i32::from(self.state.delta) * elapsed) / duration
            };
            self.state.current = (i32::from(self.state.start) + walked) as i16;
        }
        if (self.state.elapsed as i16) < (self.state.duration as i16) {
            RampState::Running
        } else {
            self.state.active = false;
            self.state.current = self.state.target;
            RampState::Finished
        }
    }
}
