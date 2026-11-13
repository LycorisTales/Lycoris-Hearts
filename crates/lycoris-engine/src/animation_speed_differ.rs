#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnimationSpeedFromDiffer {
    /// Displacement per tick that plays the animation at speed 1; zero
    /// disables the speed.
    pub rate: f32,
}

impl AnimationSpeedFromDiffer {
    pub fn admitted(data_attached: bool, no_render: bool, halt_mask: u8) -> bool {
        data_attached && !no_render && halt_mask == 0
    }

    /// The command has already checked the sub-manager/record; negative source
    /// values are stored as positive.
    pub fn set_rate(&mut self, value: f32) {
        self.rate = value.abs();
    }

    pub fn playing_speed(&self, published_differ: [f32; 3], has_animation: bool) -> Option<f32> {
        if self.rate == 0.0 || !has_animation {
            return None;
        }
        let [x, y, z] = published_differ;
        let length = (x * x + y * y + z * z).sqrt();
        Some(length / self.rate)
    }

    pub fn fold_digest(&self, mut emit: impl FnMut(u32)) {
        emit(self.rate.to_bits());
    }
}

#[cfg(test)]
#[path = "../tests/unit/animation_speed_differ/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/animation_speed_differ/world_command_tests.rs"]
mod world_command_tests;
