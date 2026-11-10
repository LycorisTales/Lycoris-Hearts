//! The common USA memory-card manager's opening and final fades, and the
//! host paint transition.
use lycoris_engine::fade::ColorFade;
use std::io;

/// The last act of both memory-card managers' `winLoading` (field USA
/// 0x3AE720..0x3AE734, title 0x38912C..0x389144): `SetColorFade(0x80000000,
/// 0, 12, 0x11)`, the screen fading in from black as the windows come in.
/// It replaces the caller's held black, so the first frame is black.
pub struct OpenFade {
    fade: ColorFade,
    corners: Option<[u32; 4]>,
}
impl OpenFade {
    pub fn new() -> io::Result<Self> {
        let mut fade = ColorFade::new(0x8000_0000, 0, 12.0, 0x11, 0)?;
        let corners = fade.run(1.0, false)?;
        Ok(Self { fade, corners })
    }
    /// One step a frame; held clear once done, when it draws nothing.
    pub fn advance(&mut self, mut delta: f32) -> io::Result<()> {
        if !delta.is_finite() || delta < 0.0 {
            return Err(io::Error::other("invalid open-fade delta"));
        }
        while delta > 0.0 && self.corners.is_some() {
            if self.fade.working() != 1 {
                self.corners = None;
                break;
            }
            let step = delta.min(1.0);
            self.corners = self.fade.run(step, false)?;
            delta -= step;
        }
        Ok(())
    }
    pub fn corners(&self) -> Option<[u32; 4]> {
        self.corners
    }
    pub fn finished(&self) -> bool {
        self.corners.is_none()
    }
}

pub struct CloseFade {
    fade: ColorFade,
    corners: Option<[u32; 4]>,
    exit_ready: bool,
    rendered: bool,
    painted: bool,
}
impl CloseFade {
    pub fn new() -> io::Result<Self> {
        let mut fade = ColorFade::new(0, 0x80000000, 12.0, 0x11, 0)?;
        fade.run(1.0, false)?;
        let corners = fade.run(1.0, false)?;
        Ok(Self {
            fade,
            corners,
            exit_ready: false,
            rendered: false,
            painted: false,
        })
    }
    pub fn advance(&mut self, mut delta: f32) -> io::Result<()> {
        if !delta.is_finite() || delta < 0.0 {
            return Err(io::Error::other("invalid close-fade delta"));
        }
        while delta > 0.0 && !self.exit_ready {
            // state_exit388650 /3ADC80 tests working before SceneAfter and
            // selects state_exit2 for the next Run. ColorFade draws elapsed
            // before increment (2B1068..10A4); post-Run testing loses black.
            self.exit_ready = self.fade.working() != 1;
            let step = delta.min(1.0);
            self.corners = self.fade.run(step, false)?;
            delta -= step;
        }
        Ok(())
    }
    pub fn corners(&self) -> Option<[u32; 4]> {
        self.corners
    }
    pub fn awaiting_paint(&self) -> bool {
        self.exit_ready && !self.painted
    }
    pub fn ready(&self) -> bool {
        self.exit_ready && self.painted
    }
    pub fn rendered(&mut self) {
        self.rendered = self.exit_ready && self.corners == Some([0x80000000; 4]);
    }
    pub fn painted(&mut self) {
        if self.rendered {
            self.painted = true;
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/save_load_fade/tests.rs"]
mod tests;
