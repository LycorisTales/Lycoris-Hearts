use lycoris_formats::{evd::Instruction, reader::Reader};
use std::io;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DissolveFade {
    pub id: u64,
    start: u32,
    end: u32,
    elapsed: f32,
    duration: f32,
    delay: f32,
    ready: bool,
    active: bool,
    exclusive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DissolveFrame {
    pub id: u64,
    pub color: u32,
    pub capture_pending: bool,
}

impl DissolveFade {
    pub fn new(
        id: u64,
        start: u32,
        end: u32,
        duration: f32,
        flags: u32,
        delay: f32,
    ) -> io::Result<Self> {
        if !duration.is_finite() || duration < 0. || !delay.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid dissolve parameters",
            ));
        }
        Ok(Self {
            id,
            start,
            end,
            elapsed: if duration == 0. { 1. } else { 0. },
            duration: if duration == 0. { 1. } else { duration },
            delay,
            ready: false,
            active: true,
            exclusive: flags & 0x10 != 0,
        })
    }
    pub fn capture_ready(&mut self, id: u64) {
        if self.id == id {
            self.ready = true;
        }
    }
    pub fn working(&self) -> u8 {
        if !self.active {
            0
        } else if !self.ready {
            5
        } else {
            1
        }
    }
    pub fn stop(&mut self) {
        self.active = false;
    }
    pub fn run(&mut self, delta: f32) -> io::Result<Option<DissolveFrame>> {
        if !delta.is_finite() || delta < 0. {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid dissolve delta",
            ));
        }
        if !self.active {
            return Ok(None);
        }
        if self.elapsed >= self.duration {
            self.active = false;
            return Ok(None);
        }
        let t = self.elapsed / self.duration;
        let mut color = 0u32;
        for shift in [0, 8, 16, 24] {
            let start = ((self.start >> shift) & 255) as i32;
            let end = ((self.end >> shift) & 255) as i32;
            let channel = start + ((end - start) as f32 * t) as i32;
            color |= (channel.min(255) as u32) << shift;
        }
        let frame = DissolveFrame {
            id: self.id,
            color,
            capture_pending: !self.ready,
        };
        if self.ready {
            if self.delay == 0. {
                self.elapsed = (self.elapsed + delta).min(self.duration);
            } else if self.delay > 0. {
                self.delay = (self.delay - delta).max(0.);
            }
        }
        Ok(Some(frame))
    }
    /// Manager exclusivity only applies after the captured picture is usable.
    pub fn take_exclusive(&mut self) -> bool {
        let exclusive = self.active && self.ready && self.exclusive;
        if exclusive {
            self.exclusive = false;
        }
        exclusive
    }
}

/// The three manager slots have different concrete effects; each owns its
/// publication type. A future combined effect enum can share one packet type.
pub trait FadeEffect {
    type Frame;
    fn update(&mut self, delta: f32, half_alpha: bool) -> io::Result<Option<Self::Frame>>;
    fn working(&self) -> u8;
    fn exclusive(&self) -> bool;
    fn clear_exclusive(&mut self);
    fn stop(&mut self);
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct FadeManager<E> {
    slots: [Option<E>; 3],
}

impl<E: FadeEffect> FadeManager<E> {
    /// Explicit empty profile, not a reconstruction of engine initialization.
    pub fn empty() -> Self {
        Self {
            slots: [None, None, None],
        }
    }
    pub fn get(&self, slot: usize) -> Option<&E> {
        self.slots.get(slot).and_then(Option::as_ref)
    }
    pub fn replace(&mut self, slot: usize, effect: E) -> io::Result<()> {
        let target = self.slots.get_mut(slot).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid fade manager slot")
        })?;
        if let Some(previous) = target {
            previous.stop();
        }
        *target = Some(effect);
        Ok(())
    }
    pub fn stop(&mut self, slot: usize) {
        if let Some(Some(effect)) = self.slots.get_mut(slot) {
            effect.stop();
        }
    }

    pub fn run(&mut self, delta: f32, half_alpha: bool) -> io::Result<[Option<E::Frame>; 3]> {
        let mut frames = [None, None, None];
        for index in 0..3 {
            let Some(effect) = self.slots[index].as_mut() else {
                continue;
            };
            frames[index] = effect.update(delta, half_alpha)?;
            if effect.exclusive() && effect.working() & 5 == 1 {
                for (other_index, other) in self.slots.iter_mut().enumerate() {
                    if other_index != index {
                        if let Some(other) = other {
                            other.stop();
                        }
                        frames[other_index] = None;
                    }
                }
                if let Some(effect) = self.slots[index].as_mut() {
                    effect.clear_exclusive();
                }
            }
        }
        Ok(frames)
    }
}

impl FadeEffect for ColorFade {
    type Frame = [u32; 4];
    fn update(&mut self, delta: f32, half_alpha: bool) -> io::Result<Option<Self::Frame>> {
        self.run(delta, half_alpha)
    }
    fn working(&self) -> u8 {
        ColorFade::working(self)
    }
    fn exclusive(&self) -> bool {
        self.flags & 0x10 != 0
    }
    fn clear_exclusive(&mut self) {
        self.flags &= !0x10;
    }
    fn stop(&mut self) {
        ColorFade::stop(self);
    }
}

/// Vertex delays in debug fDelayTable35BBD0 (11 sixteen-byte rows). Curves
/// 11..14 read on into USA 32E1E0..32E21C (pfnParamTbl, pszBuff, @14984):
/// every word there has a zero exponent, which the EE FPU's mul.s at
/// 2B121C reads as zero, so those rows delay nothing. Curve 15 is
/// [`CURVE_15_WORDS`].
const DELAYS: [[f32; 4]; 15] = [
    [0., 0., 0., 0.],
    [0., 0., 0.5, 0.5],
    [0.5, 0., 0.7, 0.5],
    [0.5, 0., 0.5, 0.],
    [0.7, 0.5, 0.5, 0.],
    [0.5, 0.5, 0., 0.],
    [0.5, 0.7, 0., 0.5],
    [0., 0.5, 0., 0.5],
    [0., 0.5, 0.5, 0.7],
    [0.5, 0., 0., 0.5],
    [0., 0.5, 0.5, 0.],
    [0., 0., 0., 0.],
    [0., 0., 0., 0.],
    [0., 0., 0., 0.],
    [0., 0., 0., 0.],
];

/// Curve 15's row, USA 32E220..32E22C: a constant PMF initializer (only
/// CBattleMain::State_Start 2B68C4 reads it; nothing writes it).
const CURVE_15_WORDS: [u32; 4] = [0, 0xffff_ffff, 0x003d_2b90, 0];

/// SetParam 2B121C `mul.s` on one raw delay word. The EE has no NaN or
/// infinity: exponent 255 is a normal value past 2^128 and an overflow
/// clamps to the largest magnitude, which every later reader (c.lt.s at
/// 2B1224, cvt.w.s at 2B0F44) sees like `f32::MAX`. A zero exponent reads
/// as zero.
fn ee_delay(duration: f32, word: u32) -> f32 {
    let negative = (word >> 31 != 0) != duration.is_sign_negative();
    let exponent = (word >> 23) & 0xff;
    if exponent == 0 || duration == 0. {
        return if negative { -0. } else { 0. };
    }
    if exponent < 0xff {
        return duration * f32::from_bits(word);
    }
    let factor = (1. + f64::from(word & 0x7f_ffff) / f64::from(1u32 << 23)) * 2f64.powi(128);
    let product = f64::from(duration.abs()) * factor;
    let magnitude = if product >= f64::from(f32::MAX) {
        f32::MAX
    } else {
        // mul.s truncates toward zero.
        let nearest = product as f32;
        if f64::from(nearest) > product {
            f32::from_bits(nearest.to_bits() - 1)
        } else {
            nearest
        }
    };
    if negative { -magnitude } else { magnitude }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ColorFade {
    start: u32,
    end: u32,
    flags: u32,
    elapsed: f32,
    total: f32,
    max_delay: f32,
    delays: [f32; 4],
    active: bool,
}

impl ColorFade {
    pub fn new(start: u32, end: u32, duration: f32, flags: u32, curve: u8) -> io::Result<Self> {
        if !duration.is_finite() || duration < 0. {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "invalid fade duration",
            ));
        }
        let delays = if curve == 15 {
            CURVE_15_WORDS.map(|word| ee_delay(duration, word))
        } else {
            let row = DELAYS.get(usize::from(curve)).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "fade curve outside authored table",
                )
            })?;
            row.map(|factor| duration * factor)
        };
        let mut max_delay = 0.;
        for delay in delays {
            if max_delay < delay {
                max_delay = delay;
            }
        }
        let mut total = duration + max_delay;
        if !total.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "fade duration overflow",
            ));
        }
        let elapsed = if total == 0. {
            total = 1.;
            1.
        } else {
            0.
        };
        Ok(Self {
            start,
            end,
            flags,
            elapsed,
            total,
            max_delay,
            delays,
            active: true,
        })
    }

    /// Get-current-color used by Command67 reads endpoint18, not interpolation.
    pub fn target_color(&self) -> u32 {
        self.end
    }
    pub fn stop(&mut self) {
        self.active = false;
    }
    pub fn working(&self) -> u8 {
        if !self.active {
            0
        } else if self.flags & 1 != 0 && self.total <= self.elapsed {
            3
        } else {
            1
        }
    }

    /// ColorFade::Run output in engine vertex order. Draw uses elapsed before
    /// increment; an unheld completed fade releases on the following call.
    /// `half_alpha` supplies the global render-mode bit tested at2CA608.
    pub fn run(&mut self, delta: f32, half_alpha: bool) -> io::Result<Option<[u32; 4]>> {
        if !self.active {
            return Ok(None);
        }
        if self.elapsed >= self.total && self.flags & 1 == 0 {
            self.active = false;
            return Ok(None);
        }
        if !delta.is_finite() || delta < 0. {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "invalid fade update delta",
            ));
        }
        let denominator = (self.total as i32).wrapping_sub(self.max_delay as i32);
        if denominator <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "invalid integer fade denominator",
            ));
        }
        let colors = self.delays.map(|delay| {
            let numerator = (self.elapsed as i32).wrapping_sub(delay as i32);
            let t = (numerator as f32 / denominator as f32).clamp(0., 1.);
            let mut packed = 0;
            for shift in [0, 8, 16, 24] {
                let start = ((self.start >> shift) & 255) as f32;
                let end = ((self.end >> shift) & 255) as f32;
                let channel = (start * (1. - t) + end * t) as u32;
                packed |= channel << shift;
            }
            if half_alpha {
                (packed & 0xffffff) | ((packed & 0xfe000000) >> 1)
            } else {
                packed
            }
        });
        if self.elapsed < self.total {
            self.elapsed = (self.elapsed + delta).min(self.total);
        }
        Ok(Some(colors))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FadeRequest {
    Color {
        start: u32,
        end: u32,
        duration: f32,
        flags: u32,
        curve: u8,
    },
    Dissolve {
        start: u32,
        end: u32,
        duration: f32,
        flags: u32,
        value: f32,
    },
    BattleIn {
        duration: f32,
        flags: u32,
    },
}

/// None is the engine's no-call path for modes3..15. Current color is read
/// lazily only for presetF. An absent current fade supplies RGB zero; the
/// caller must distinguish absence from unknown state before supplying it.
/// `step_register` is the handler's int parameter (a1), read only by presets
/// 2..14, which leave it unchanged as the colour word (USA2D7E08 -> 2D7E50).
/// StepProcess2C5A18 passes its own int: the slot index from Run2C57A0,
/// SetScriptNumber2C668C and Command04 2CD874, or -1 from StopScript2C5E30
/// and AnimationSeqProc28BE04.
pub fn command_67(
    command: &Instruction<'_>,
    step_register: impl FnOnce() -> io::Result<u32>,
    current_color: impl FnOnce() -> io::Result<u32>,
) -> io::Result<Option<FadeRequest>> {
    if command.opcode() != 0x67 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected Command67",
        ));
    }
    let reader = Reader::new(command.operands);
    let read_error = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let first = reader.u32(0).map_err(read_error)?;
    let duration = (first & 0xffff) as f32;
    let control = first >> 16;
    Ok(match command.argument() >> 4 {
        0 => {
            let (rgb, alpha) = if control & 4 != 0 {
                let color = reader.u32(4).map_err(read_error)?;
                (color & 0xffffff, color & 0xff000000)
            } else {
                let rgb = match control >> 12 {
                    0 => 0,
                    1 => 0xe8e8e8,
                    // USA2D7E28..2D7E4C: gpFade slot0 endpoint +18, low 24 bits.
                    15 => current_color()? & 0xffffff,
                    // USA2D7E08: a1 is not reassigned; its whole word is the
                    // colour before the alpha OR at 2D7E70.
                    _ => step_register()?,
                };
                (rgb, 0x80000000)
            };
            let (start, end) = if control & 1 == 0 {
                (rgb | alpha, rgb)
            } else {
                (rgb, rgb | alpha)
            };
            Some(FadeRequest::Color {
                start,
                end,
                duration,
                flags: 0x10 | ((control >> 1) & 1),
                curve: ((control >> 8) & 15) as u8,
            })
        }
        1 => {
            let value = if control & 1 != 0 {
                match reader.u16(4).map_err(read_error)? {
                    65535 => -1.,
                    value => f32::from(value),
                }
            } else {
                0.
            };
            Some(FadeRequest::Dissolve {
                start: 0x80808080,
                end: 0x00808080,
                duration,
                flags: control | 0x10,
                value,
            })
        }
        2 => Some(FadeRequest::BattleIn {
            duration,
            flags: control | 0x10,
        }),
        _ => None,
    })
}
