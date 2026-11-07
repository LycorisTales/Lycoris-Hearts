pub const WRAP_FRAME: f32 = 160_704_000.0;

pub const SETTING_MAP_SPEED: f32 = 1.0;

pub const SETTLED_FLAG: u16 = 0x1000;

pub const HALT_SCENE_ENVIRONMENT: u8 = 0x08;

pub const HALT_SCRIPT: u8 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MapAnimationClock {
    pub frame: f32,

    pub speed: f32,

    pub halt: u8,

    pub settled: bool,

    pub evaluated: Option<f32>,
}

impl Default for MapAnimationClock {
    fn default() -> Self {
        Self {
            frame: 0.0,
            speed: 0.0,
            halt: 0,
            settled: false,
            evaluated: None,
        }
    }
}

impl MapAnimationClock {
    pub fn run(&mut self, sync: f32) {
        if !self.settled {
            self.evaluated = None;
            return;
        }

        if self.halt != 0 {
            return;
        }

        self.evaluated = Some(self.frame);

        let advanced = self.frame + sync * self.speed;
        self.frame = if advanced <= WRAP_FRAME {
            advanced
        } else {
            0.0
        };
    }

    pub fn detach(&mut self) {
        self.frame = 0.0;
        self.speed = 0.0;
        self.settled = false;
        self.evaluated = None;
    }

    pub fn setting_map(&mut self) {
        self.speed = SETTING_MAP_SPEED;
        self.settled = true;
    }

    pub fn set_frame(&mut self, frame: f32) {
        self.frame = frame;
    }

    pub fn set_halt(&mut self, mask: u8, value: u8) {
        self.halt = (self.halt & !value) | (mask & value);
    }

    #[must_use]
    pub fn halt_byte(&self) -> u8 {
        self.halt
    }

    /// The frame a picture of this Run must sample the map's SAF channels at,
    /// or `None` when the stage did not run.
    #[must_use]
    pub fn evaluated_frame(&self) -> Option<f32> {
        self.evaluated
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/map_animation/tests.rs"]
mod tests;
