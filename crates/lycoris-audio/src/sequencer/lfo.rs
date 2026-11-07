//! USA `Csm_` track LFO, voice state and independent two-halfword random source.
//!
//! Controllers 1..4 store depth, note-on delay, phase step and depth fade at
//! track +22/+20/+23/+24. Voice Run1950 follows the ordinary dirty writes.

use super::PITCH_TABLE;

/// Module BSS +6A4C/+6A4E, not the gameplay random stream. 50F0 uses a signed
/// i16 remainder; a zero limit returns without advancing either halfword.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct CsmRandom {
    pub(super) previous: u16,
    pub(super) current: u16,
}

impl CsmRandom {
    pub(super) fn draw(&mut self, limit: i32) -> i32 {
        if limit == 0 {
            return 0;
        }
        let next = self
            .previous
            .wrapping_add(self.current)
            .wrapping_add(0x3711);
        self.previous = self.current;
        self.current = next;
        i32::from(next as i16) % limit
    }
}

/// Voice +06/+08 retain the latest ordinary pitch and folded table index;
/// +0C/+0E/+12 retain LFO phase, remaining delay and depth fade progress.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct LfoState {
    pub(super) base_pitch: u16,
    pub(super) pitch_note: u8,
    pub(super) phase: u16,
    pub(super) delay: u16,
    pub(super) fade_counter: u8,
}

impl LfoState {
    /// The allocation memset3064 clears phase and fade; 31C0 copies delay.
    pub(super) fn new(delay: u16) -> Self {
        Self {
            delay,
            ..Self::default()
        }
    }

    /// E64 stores the folded note before the portamento calculation, then
    /// stores the resulting ordinary pitch at1220. The LFO does not overwrite it.
    pub(super) fn set_pitch(&mut self, pitch: u16, note: u8) {
        self.base_pitch = pitch;
        self.pitch_note = note;
    }

    pub(super) fn step(
        &mut self,
        depth: u8,
        speed: u8,
        fade: u8,
        random: &mut CsmRandom,
    ) -> Option<u16> {
        // Disabled LFOs retain all voice counters, including the note-on delay.
        if depth == 0 {
            return None;
        }
        if self.delay != 0 {
            self.delay -= 1;
            return None;
        }
        let amplitude = if self.fade_counter < fade {
            self.fade_counter = self.fade_counter.wrapping_add(1);
            ((i32::from(depth) << 16) / i32::from(fade) * i32::from(self.fade_counter)) >> 16
        } else {
            i32::from(depth)
        };
        self.phase = self.phase.wrapping_add(u16::from(speed));
        let wave = i32::from(sine(self.phase));
        // pitch_note is written by fold_note: 1..83, so both neighbours exist.
        let note = usize::from(self.pitch_note);
        let difference = if wave >= 0 {
            i32::from(PITCH_TABLE[note + 1]) - i32::from(PITCH_TABLE[note])
        } else {
            i32::from(PITCH_TABLE[note]) - i32::from(PITCH_TABLE[note - 1])
        };
        let displacement = if speed == 0 {
            ((random.draw(difference * 2) - difference) * amplitude) >> 7
        } else {
            (((difference * wave) >> 7) * amplitude) >> 12
        };
        // Unlike pitch's fine-tune divisions, these two MIPS SRA operations
        // do not add a negative bias. Preserve the low halfword and upper clamp.
        Some((i32::from(self.base_pitch) + displacement).min(0x3fff) as u16)
    }

    pub(super) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        for value in [
            u32::from(self.base_pitch),
            u32::from(self.pitch_note),
            u32::from(self.phase),
            u32::from(self.delay),
            u32::from(self.fade_counter),
        ] {
            word(value);
        }
    }
}

/// `Csm_515C` masks to a 512-step cycle and mirrors the original quarter wave.
pub(super) fn sine(phase: u16) -> i16 {
    let phase = usize::from(phase & 0x1ff);
    match phase {
        0..=127 => SINE_QUARTER[phase],
        128..=255 => SINE_QUARTER[256 - phase],
        256..=383 => -SINE_QUARTER[phase - 256],
        _ => -SINE_QUARTER[512 - phase],
    }
}

// Filled from actual USA Csm_ .rodata5B24..5C26 by the artifact staging script.
const SINE_QUARTER: [i16; 129] = [
    0, 50, 101, 151, 201, 251, 301, 351, 401, 451, 501, 551, 601, 651, 700, 750, 799, 848, 897,
    946, 995, 1044, 1092, 1141, 1189, 1237, 1285, 1332, 1380, 1427, 1474, 1521, 1567, 1614, 1660,
    1706, 1751, 1797, 1842, 1886, 1931, 1975, 2019, 2062, 2106, 2149, 2191, 2234, 2276, 2317, 2359,
    2399, 2440, 2480, 2520, 2559, 2598, 2637, 2675, 2713, 2751, 2788, 2824, 2861, 2896, 2932, 2967,
    3001, 3035, 3068, 3102, 3134, 3166, 3198, 3229, 3260, 3290, 3320, 3349, 3378, 3406, 3433, 3461,
    3487, 3513, 3539, 3564, 3588, 3612, 3636, 3659, 3681, 3703, 3724, 3745, 3765, 3784, 3803, 3822,
    3839, 3857, 3873, 3889, 3905, 3920, 3934, 3948, 3961, 3973, 3985, 3996, 4007, 4017, 4027, 4036,
    4044, 4052, 4059, 4065, 4071, 4076, 4081, 4085, 4088, 4091, 4093, 4095, 4096, 4096,
];
