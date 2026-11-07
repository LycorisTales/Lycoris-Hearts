//! USA CMosaicFilterForMyopia (0x3B1950 / 0x3B1AE0). The controller
//! advances once per native Run, independently of the scene Sync value.

#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MyopiaFrame {
    pub intensity: f32,
    /// CManager append serial, independent of the owning character slot.
    pub registration: u64,
    /// Retained filters continue drawing after controlled-hero changes.
    /// ActorStore bounds one filter per live owner to196, in task order.
    pub extra_count: u8,
    #[serde_as(as = "[_; crate::actors::ACTOR_SLOTS - 1]")]
    pub extra_intensities: [f32; crate::actors::ACTOR_SLOTS - 1],
    #[serde_as(as = "[_; crate::actors::ACTOR_SLOTS - 1]")]
    pub extra_registrations: [u64; crate::actors::ACTOR_SLOTS - 1],
}

impl MyopiaFrame {
    pub fn single(intensity: f32) -> Self {
        Self {
            intensity,
            registration: u64::MAX,
            extra_count: 0,
            extra_intensities: [0.0; crate::actors::ACTOR_SLOTS - 1],
            extra_registrations: [0; crate::actors::ACTOR_SLOTS - 1],
        }
    }
    pub fn intensities(&self) -> impl Iterator<Item = f32> + '_ {
        std::iter::once(self.intensity).chain(
            self.extra_intensities[..usize::from(self.extra_count)]
                .iter()
                .copied(),
        )
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.extra_count));
        for value in self.intensities() {
            fold(value.to_bits());
        }
        for value in self.registrations() {
            fold(value as u32);
            fold((value >> 32) as u32);
        }
    }
    pub fn registrations(&self) -> impl Iterator<Item = u64> + '_ {
        std::iter::once(self.registration).chain(
            self.extra_registrations[..usize::from(self.extra_count)]
                .iter()
                .copied(),
        )
    }
    pub const HALF_EXTENT: f32 = 1000.0;
    pub const UV_SCALE: f32 = f32::from_bits(0x3f78_51ec);
    /// SetMosaicLevel(1), native CLAMP.WMS/WMT=REGION_REPEAT.
    pub const TEXEL_MASK: u32 = 0x1f8;

    /// PrepareForRendering 0x306318 uses CVT.W, whose normal mode rounds
    /// to the nearest even integer. RGB remains GS neutral 128.
    pub fn alpha(self) -> u8 {
        (128.0 * self.intensity).round_ties_even() as u8
    }
    pub fn blended(self) -> bool {
        self.intensity != 1.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MyopiaMosaic {
    elapsed: f32,
    intensity: f32,
    controller: bool,
    neglected: bool,
    warmup: u8,
}

impl MyopiaMosaic {
    /// Native pool exhaustion immediately selects intensity one. The host
    /// supplies allocation availability; a missing source is not exhaustion.
    pub fn new(controller_available: bool, neglected: bool) -> Self {
        Self {
            elapsed: 0.0,
            intensity: if controller_available { 0.0 } else { 1.0 },
            controller: controller_available,
            neglected,
            warmup: 2,
        }
    }
    pub fn set_neglect(&mut self, neglected: bool) {
        self.neglected = neglected;
    }
    pub fn run(&mut self, paused: bool) {
        // InitObject 0x3067AC defers drawing until the second base Run
        // clears object flag 0x40. This counter also runs while paused.
        self.warmup = self.warmup.saturating_sub(1);
        if !self.controller || paused {
            return;
        }
        self.elapsed += f32::from_bits(0x3d08_8889);
        // AddControlPoint accepts null tangents as zero (0x1D2EF0).
        // GetCoefficient 0x21E5C0 uses this multiplication order. The
        // after-range controller retains the final value at elapsed >= 1.
        self.intensity = if self.elapsed >= 1.0 {
            1.0
        } else {
            let t = self.elapsed;
            (t * t) * (3.0 - (2.0 * t))
        };
        if self.elapsed >= 1.0 {
            self.controller = false;
        }
    }
    pub fn frame(self) -> Option<MyopiaFrame> {
        (!self.neglected && self.warmup == 0).then_some(MyopiaFrame::single(self.intensity))
    }
    pub fn fold_digest(self, fold: &mut impl FnMut(u32)) {
        for word in [
            self.elapsed.to_bits(),
            self.intensity.to_bits(),
            u32::from(self.controller),
            u32::from(self.neglected),
            u32::from(self.warmup),
        ] {
            fold(word);
        }
    }
}

/// The named cure emitter's constructor parameters. Its rotation and actor
/// position remain owned by the normal hierarchy and camera tasks.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MyopiaCureParameters {
    pub camera_depth: f32,
    pub emission_extent: [f32; 4],
    pub texture_scale_multiplier: f32,
}
impl MyopiaCureParameters {
    /// USA 0x3B1700..0x3B179C. Widescreen reads Radi.config bit1, rather
    /// than estimating the aspect ratio from the output surface.
    pub fn from_lens(
        near: f32,
        scale_254: f32,
        scale_258: f32,
        angle_260: f32,
        widescreen: bool,
    ) -> Self {
        let camera_depth = near + 50.0;
        let adjusted_depth = camera_depth / (scale_254 * scale_258);
        let half_width = adjusted_depth * (0.5 * angle_260).tan();
        let half_height = (if widescreen { 0.5625 } else { 0.75 }) * half_width;
        Self {
            camera_depth,
            emission_extent: [half_width, 0.8 * half_height, 0.0, 1.0],
            texture_scale_multiplier: adjusted_depth / 600.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usa_myopia_is_zero_tangent_hermite_with_fixed_run_clock() {
        let mut mosaic = MyopiaMosaic::new(true, false);
        assert!(mosaic.frame().is_none());
        mosaic.run(true);
        assert_eq!(mosaic.intensity, 0.0);
        assert!(mosaic.frame().is_none());
        mosaic.run(false);
        let t = f32::from_bits(0x3d08_8889);
        assert_eq!(
            mosaic.frame().unwrap().intensity.to_bits(),
            ((t * t) * (3.0 - 2.0 * t)).to_bits()
        );
        for _ in 1..30 {
            mosaic.run(false);
        }
        assert_eq!(mosaic.frame().unwrap().intensity, 1.0);
        let completed = mosaic;
        mosaic.run(false);
        assert_eq!(mosaic, completed);
        mosaic.set_neglect(true);
        assert!(mosaic.frame().is_none());
        mosaic.set_neglect(false);
        assert_eq!(mosaic.frame().unwrap().intensity, 1.0);
        let mut immediate = MyopiaMosaic::new(false, false);
        immediate.run(true);
        immediate.run(true);
        assert_eq!(immediate.frame().unwrap().intensity, 1.0);
    }
    #[test]
    fn usa_cure_emission_uses_lens_and_config_aspect() {
        let normal =
            MyopiaCureParameters::from_lens(100.0, 2.0, 0.5, std::f32::consts::FRAC_PI_2, false);
        let wide =
            MyopiaCureParameters::from_lens(100.0, 2.0, 0.5, std::f32::consts::FRAC_PI_2, true);
        assert_eq!(normal.camera_depth, 150.0);
        assert_eq!(normal.emission_extent, [150.0, 90.0, 0.0, 1.0]);
        assert_eq!(wide.emission_extent, [150.0, 67.5, 0.0, 1.0]);
        assert_eq!(normal.texture_scale_multiplier, 0.25);
    }
}
