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
    /// The camera's +0x3D4 word, which CCameraManager::Run turns into the
    /// layer counts (1B5E5C..1B5EC4); SelectCamera stores 1 (27A21C..27A2A8).
    pub layer_base_3d4: i32,
    /// The +0x3D8 byte, the filter's +0x5FC shift ceiling (1B5EC8..1B5EF4).
    pub shift_3d8: u8,
    /// The +0x3D9 byte. The filter's +0x604 takes it raised to at least 3
    /// (1B5EF8..1B5F20, `slti 3` then `addiu 3`), so CHDR_FrameFilter::DOF's
    /// mode arms 0-2 (1CC310..1CC324) never run from a camera: no value
    /// changes the picture.
    pub mode_3d9: u8,
    /// The +0x3CC/+0x3D0 words through `cvt.s.w` (1B506C, 1B5080): the GS
    /// depth at the far and the near plane of the ScreenMatrix whose z the
    /// filter's focus plane reads (1B5F28..1B5FE8).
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
        // A lens no SetValue store reached stands for SelectCamera's +0x3D4,
        // +0x3D8 and +0x3D9 (27A21C..27A2A8) and the placement's depth words.
        let depth = |word: Option<u32>, default: f32| {
            word.map_or(default, |word| {
                crate::camera_runtime::r5900::cvt_s_w(word as i32)
            })
        };
        Self {
            behind: lens.manager_3e0,
            front: lens.manager_3e1,
            // CCameraManager::Run reads +0x244 (1B5E4C) before CAutoFocus::Run
            // rewrites it in the same frame (1B3838).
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

    /// The ScreenMatrix depth `a + b / z` with the camera's own +0x3CC (z at
    /// the far plane) and +0x3D0 (z at the near plane).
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

    /// The filter's +0x4C8: +0x3D4 + 1 while +0x3D4 is below 4, else 4
    /// (1B5EA0..1B5EC0), a signed compare on the word.
    #[must_use]
    pub const fn layers_behind(&self) -> u32 {
        if self.behind {
            let base = self.layer_base_3d4;
            (if base < 4 { base.wrapping_add(1) } else { 4 }) as u32
        } else {
            0
        }
    }

    /// The filter's +0x4CC: with +0x3E1, +0x3D4 + 1 while +0x3D4 is below 2,
    /// else 2 (1B5E68..1B5E98); 0 without.
    #[must_use]
    pub const fn layers_front(&self) -> u32 {
        if self.behind && self.front {
            let base = self.layer_base_3d4;
            (if base < 2 { base.wrapping_add(1) } else { 2 }) as u32
        } else {
            0
        }
    }

    /// The filter's +0x5FC: the +0x3D8 byte, at most 8 (1B5EC8..1B5EF4).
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
