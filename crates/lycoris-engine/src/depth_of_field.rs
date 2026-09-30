use crate::camera_runtime::CameraLens;

pub const LAYER_BASE_3D4: u32 = 1;

pub const SHIFT_CEILING_3D8: u32 = 3;

pub const MODE_3D9: u32 = 1;

pub const Z_AT_FAR_3CC: f32 = 0.0;

pub const Z_AT_NEAR_3D0: f32 = 15_728_639.0;

pub const FOCUS_FLOOR: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusDepthState {
    pub behind: bool,

    pub front: bool,

    pub focus_distance: f32,

    pub f_value: f32,

    pub scale_x: f32,

    pub window_width: f32,

    pub near_z: f32,

    pub far_z: f32,

    pub window_height: f32,

    pub ratio_27c: f32,
}

pub const REDUCED_FRAME_MAX: u32 = 128;

impl FocusDepthState {
    /// The state a camera with no depth of field publishes.
    #[must_use]
    pub const fn off() -> Self {
        Self {
            behind: false,
            front: false,
            focus_distance: 0.0,
            f_value: 1.0,
            scale_x: 1.0,
            window_width: 1.0,
            near_z: 1.0,
            far_z: 2.0,
            window_height: 1.0,
            ratio_27c: 1.0,
        }
    }

    #[must_use]
    pub fn reduced_frame(&self) -> (u32, u32) {
        let max = REDUCED_FRAME_MAX;
        if !(self.window_width > 0.0 && self.window_height > 0.0 && self.ratio_27c > 0.0) {
            return (max, max);
        }
        let aspect = self.ratio_27c * self.window_width / self.window_height;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the console truncates the same product into an int at 0x001DFD04"
        )]
        if aspect > 1.0 {
            (max, ((f64::from(max) / f64::from(aspect)) as u32).max(1))
        } else {
            (((f64::from(max) * f64::from(aspect)) as u32).max(1), max)
        }
    }

    /// Read the six fields off a live lens.
    ///
    /// `scale_x` is the same `+0x278` the projection publishes; the caller
    /// supplies it because the lens stores the terms and not the product.
    #[must_use]
    pub fn from_lens(lens: &CameraLens, scale_x: f32, near_z: f32) -> Self {
        Self {
            behind: lens.manager_3e0,
            front: lens.manager_3e1,
            focus_distance: lens.distance_244,
            f_value: lens.field_250,
            scale_x,
            window_width: lens.viewport_2a0[0] - lens.viewport_290[0],
            near_z,
            far_z: lens.viewport_2a0[2],
            window_height: lens.viewport_2a0[1] - lens.viewport_290[1],
            ratio_27c: lens.ratio_27c,
        }
    }

    #[must_use]
    pub fn clamped_focus(&self) -> f32 {
        self.focus_distance.max(FOCUS_FLOOR).min(self.far_z)
    }

    #[must_use]
    pub fn console_screen_transform(&self) -> Option<(f32, f32)> {
        if !(self.near_z > 0.0 && self.far_z > self.near_z) {
            return None;
        }
        let slope = 1.0 / self.near_z - 1.0 / self.far_z;
        if slope <= 0.0 {
            return None;
        }
        let b = (Z_AT_NEAR_3D0 - Z_AT_FAR_3CC) / slope;
        let a = Z_AT_FAR_3CC - b / self.far_z;
        (a.is_finite() && b.is_finite() && b != 0.0).then_some((a, b))
    }

    #[must_use]
    pub const fn layers_behind(&self) -> u32 {
        if self.behind {
            let sum = LAYER_BASE_3D4 + 1;
            if sum < 4 { sum } else { 4 }
        } else {
            0
        }
    }

    #[must_use]
    pub const fn layers_front(&self) -> u32 {
        if self.behind && self.front {
            let sum = LAYER_BASE_3D4 + 1;
            if sum < 2 { sum } else { 2 }
        } else {
            0
        }
    }

    #[must_use]
    pub const fn active(&self) -> bool {
        self.behind && self.focus_distance > 0.0 && self.f_value > 0.0
    }
}

impl Default for FocusDepthState {
    fn default() -> Self {
        Self::off()
    }
}

#[cfg(test)]
#[path = "../tests/unit/depth_of_field/tests.rs"]
mod tests;
