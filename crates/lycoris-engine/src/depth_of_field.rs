use crate::camera_runtime::CameraLens;

pub const LAYER_BASE_3D4: u32 = 1;

pub const SHIFT_CEILING_3D8: u32 = 3;

pub const MODE_3D9: u32 = 1;

pub const Z_AT_FAR_3CC: f32 = 0.0;

pub const Z_AT_NEAR_3D0: f32 = 15_728_639.0;

pub const FOCUS_FLOOR: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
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
    /// The camera's layer base word, which the camera manager turns into the
    /// layer counts; selecting a camera stores 1.
    pub layer_base_3d4: i32,
    /// The shift byte, the filter's shift ceiling.
    pub shift_3d8: u8,
    /// The mode byte. The filter takes it raised to at least 3, so the
    /// depth-of-field mode branches 0-2 never run from a camera: no value
    /// changes the picture.
    pub mode_3d9: u8,
    /// The camera's two depth words through `cvt.s.w`: the GS depth at the far
    /// and the near plane of the screen matrix whose z the filter's focus
    /// plane reads.
    pub depth_3cc: f32,
    pub depth_3d0: f32,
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
            layer_base_3d4: LAYER_BASE_3D4 as i32,
            shift_3d8: SHIFT_CEILING_3D8 as u8,
            mode_3d9: MODE_3D9 as u8,
            depth_3cc: Z_AT_FAR_3CC,
            depth_3d0: Z_AT_NEAR_3D0,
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
            reason = "the game truncates the same product to an integer"
        )]
        if aspect > 1.0 {
            (max, ((f64::from(max) / f64::from(aspect)) as u32).max(1))
        } else {
            (((f64::from(max) * f64::from(aspect)) as u32).max(1), max)
        }
    }

    /// Read the six fields off a live lens.
    ///
    /// `scale_x` is the same x scale the projection publishes; the caller
    /// supplies it because the lens stores the terms and not the product.
    #[must_use]
    pub fn from_lens(lens: &CameraLens, scale_x: f32, near_z: f32) -> Self {
        // A lens no value store reached stands for a selected camera's layer
        // base, shift and mode bytes and the placement's depth words.
        let depth = |word: Option<u32>, default: f32| {
            word.map_or(default, |word| {
                crate::camera_runtime::r5900::cvt_s_w(word as i32)
            })
        };
        Self {
            behind: lens.manager_3e0,
            front: lens.manager_3e1,
            // The camera manager reads the focus distance before the auto
            // focus rewrites it in the same frame.
            focus_distance: lens.dof_focus_244.unwrap_or(lens.distance_244),
            f_value: lens.field_250,
            scale_x,
            window_width: lens.viewport_2a0[0] - lens.viewport_290[0],
            near_z,
            far_z: lens.viewport_2a0[2],
            window_height: lens.viewport_2a0[1] - lens.viewport_290[1],
            ratio_27c: lens.ratio_27c,
            layer_base_3d4: lens
                .word_3d4
                .map_or(LAYER_BASE_3D4 as i32, |word| word as i32),
            shift_3d8: lens.stored_3d8[0].unwrap_or(SHIFT_CEILING_3D8 as u8),
            mode_3d9: lens.stored_3d8[1].unwrap_or(MODE_3D9 as u8),
            depth_3cc: depth(lens.depth_3cc, Z_AT_FAR_3CC),
            depth_3d0: depth(lens.depth_3d0, Z_AT_NEAR_3D0),
        }
    }

    #[must_use]
    pub fn clamped_focus(&self) -> f32 {
        self.focus_distance.max(FOCUS_FLOOR).min(self.far_z)
    }

    /// The screen matrix depth `a + b / z` with the camera's own z at the far
    /// plane and z at the near plane.
    #[must_use]
    pub fn console_screen_transform(&self) -> Option<(f32, f32)> {
        if !(self.near_z > 0.0 && self.far_z > self.near_z) {
            return None;
        }
        let slope = 1.0 / self.near_z - 1.0 / self.far_z;
        if slope <= 0.0 {
            return None;
        }
        let b = (self.depth_3d0 - self.depth_3cc) / slope;
        let a = self.depth_3cc - b / self.far_z;
        (a.is_finite() && b.is_finite() && b != 0.0).then_some((a, b))
    }

    /// The filter's behind layer count: the layer base + 1 while the base is below
    /// 4, else 4, a signed compare on the word.
    #[must_use]
    pub const fn layers_behind(&self) -> u32 {
        if self.behind {
            let base = self.layer_base_3d4;
            (if base < 4 { base.wrapping_add(1) } else { 4 }) as u32
        } else {
            0
        }
    }

    /// The filter's front layer count: with the front flag, the layer base + 1
    /// while the base is below 2, else 2; 0 without.
    #[must_use]
    pub const fn layers_front(&self) -> u32 {
        if self.behind && self.front {
            let base = self.layer_base_3d4;
            (if base < 2 { base.wrapping_add(1) } else { 2 }) as u32
        } else {
            0
        }
    }

    /// The filter's shift ceiling: the shift byte, at most 8.
    #[must_use]
    pub const fn shift_ceiling(&self) -> u32 {
        if self.shift_3d8 > 8 {
            8
        } else {
            self.shift_3d8 as u32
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
