use crate::adpcm::{self, BLOCK_BYTES, BLOCK_SAMPLES};
use lycoris_formats::seqw::Adsr;

/// Pitch register step for playback at the SPU2's own 48000 Hz output rate.
pub const PITCH_UNITY: u32 = 0x1000;
/// The highest pitch value; the sound driver and the SPU2 both clamp here.
pub const PITCH_MAX: u16 = 0x3fff;
/// Envelope ceiling, PCSX2's `ADSR_MAX_VOL`.
pub const ENVELOPE_MAX: i32 = 0x7fff;
/// The SPU2 renders at this rate, so one envelope tick is one output frame.
pub const SPU2_OUTPUT_RATE: u32 = 48_000;
/// Decoded samples a voice keeps ahead of the read cursor.
const FIFO: usize = 32;

/// The 256-phase, 4-tap Gaussian interpolation table the SPU2 resamples with.
///
/// A hardware constant. Row `p` holds
/// the four taps for interpolation phase `p`. The table is symmetric
/// (`row[p][k] == row[255 - p][3 - k]`) and every row sums to `0x7F80`, which
/// the tests check rather than trusting the transcription.
pub const GAUSS_TABLE: [[i16; 4]; 256] = [
    [4807, 22963, 4871, -1],
    [4744, 22962, 4935, -1],
    [4681, 22960, 5000, -1],
    [4619, 22957, 5065, -1],
    [4557, 22953, 5131, -1],
    [4495, 22948, 5197, -1],
    [4435, 22942, 5264, -1],
    [4374, 22935, 5332, -1],
    [4315, 22927, 5399, -1],
    [4255, 22918, 5468, -1],
    [4197, 22908, 5536, -1],
    [4138, 22897, 5606, -1],
    [4081, 22885, 5676, -1],
    [4023, 22872, 5746, -1],
    [3967, 22857, 5817, -1],
    [3910, 22842, 5888, -1],
    [3855, 22826, 5959, 0],
    [3799, 22809, 6032, 0],
    [3745, 22791, 6104, 0],
    [3691, 22772, 6177, 0],
    [3637, 22752, 6251, 0],
    [3584, 22731, 6325, 0],
    [3531, 22709, 6400, 0],
    [3479, 22686, 6475, 1],
    [3427, 22662, 6550, 1],
    [3376, 22637, 6626, 1],
    [3325, 22611, 6702, 1],
    [3275, 22584, 6779, 2],
    [3225, 22556, 6856, 2],
    [3176, 22527, 6934, 2],
    [3128, 22498, 7012, 3],
    [3079, 22467, 7091, 3],
    [3032, 22435, 7170, 3],
    [2985, 22402, 7249, 4],
    [2938, 22369, 7329, 4],
    [2892, 22334, 7409, 5],
    [2846, 22299, 7490, 5],
    [2801, 22262, 7571, 6],
    [2756, 22225, 7653, 7],
    [2712, 22187, 7735, 7],
    [2668, 22148, 7817, 8],
    [2624, 22107, 7900, 9],
    [2582, 22066, 7983, 9],
    [2539, 22025, 8066, 10],
    [2497, 21982, 8150, 11],
    [2456, 21938, 8234, 12],
    [2415, 21893, 8319, 13],
    [2374, 21848, 8404, 14],
    [2334, 21801, 8489, 15],
    [2295, 21754, 8575, 16],
    [2256, 21706, 8661, 17],
    [2217, 21657, 8748, 18],
    [2179, 21607, 8834, 19],
    [2141, 21556, 8922, 21],
    [2104, 21505, 9009, 22],
    [2067, 21452, 9097, 24],
    [2031, 21399, 9185, 25],
    [1995, 21345, 9273, 27],
    [1959, 21290, 9362, 28],
    [1924, 21235, 9451, 30],
    [1890, 21178, 9541, 32],
    [1856, 21121, 9630, 33],
    [1822, 21063, 9720, 35],
    [1789, 21004, 9811, 37],
    [1756, 20944, 9901, 39],
    [1723, 20884, 9992, 41],
    [1691, 20822, 10083, 44],
    [1660, 20760, 10174, 46],
    [1628, 20698, 10266, 48],
    [1598, 20634, 10358, 51],
    [1567, 20570, 10450, 53],
    [1537, 20505, 10542, 56],
    [1508, 20439, 10635, 58],
    [1479, 20373, 10727, 61],
    [1450, 20306, 10820, 64],
    [1422, 20238, 10913, 67],
    [1394, 20169, 11007, 70],
    [1366, 20100, 11100, 73],
    [1339, 20030, 11194, 77],
    [1312, 19959, 11288, 80],
    [1286, 19888, 11382, 84],
    [1260, 19816, 11476, 87],
    [1234, 19744, 11571, 91],
    [1209, 19671, 11665, 95],
    [1184, 19597, 11760, 99],
    [1160, 19522, 11855, 103],
    [1136, 19447, 11950, 107],
    [1112, 19372, 12045, 111],
    [1089, 19295, 12140, 116],
    [1066, 19219, 12236, 120],
    [1043, 19141, 12331, 125],
    [1020, 19063, 12427, 130],
    [999, 18985, 12522, 135],
    [977, 18905, 12618, 140],
    [956, 18826, 12714, 145],
    [935, 18746, 12809, 150],
    [914, 18665, 12905, 156],
    [894, 18584, 13001, 161],
    [874, 18502, 13097, 167],
    [854, 18420, 13193, 173],
    [835, 18337, 13289, 179],
    [816, 18254, 13385, 186],
    [797, 18170, 13481, 192],
    [779, 18086, 13577, 199],
    [761, 18001, 13673, 205],
    [743, 17916, 13769, 212],
    [726, 17830, 13865, 219],
    [708, 17744, 13961, 227],
    [692, 17658, 14056, 234],
    [675, 17571, 14152, 242],
    [659, 17484, 14248, 250],
    [643, 17396, 14343, 257],
    [627, 17308, 14439, 266],
    [612, 17220, 14534, 274],
    [597, 17131, 14630, 283],
    [582, 17042, 14725, 291],
    [567, 16953, 14820, 300],
    [553, 16863, 14915, 309],
    [539, 16773, 15010, 319],
    [525, 16682, 15104, 328],
    [512, 16592, 15199, 338],
    [498, 16500, 15293, 348],
    [485, 16409, 15387, 358],
    [473, 16317, 15481, 369],
    [460, 16226, 15575, 379],
    [448, 16133, 15669, 390],
    [436, 16041, 15762, 401],
    [424, 15948, 15855, 412],
    [412, 15855, 15948, 424],
    [401, 15762, 16041, 436],
    [390, 15669, 16133, 448],
    [379, 15575, 16226, 460],
    [369, 15481, 16317, 473],
    [358, 15387, 16409, 485],
    [348, 15293, 16500, 498],
    [338, 15199, 16592, 512],
    [328, 15104, 16682, 525],
    [319, 15010, 16773, 539],
    [309, 14915, 16863, 553],
    [300, 14820, 16953, 567],
    [291, 14725, 17042, 582],
    [283, 14630, 17131, 597],
    [274, 14534, 17220, 612],
    [266, 14439, 17308, 627],
    [257, 14343, 17396, 643],
    [250, 14248, 17484, 659],
    [242, 14152, 17571, 675],
    [234, 14056, 17658, 692],
    [227, 13961, 17744, 708],
    [219, 13865, 17830, 726],
    [212, 13769, 17916, 743],
    [205, 13673, 18001, 761],
    [199, 13577, 18086, 779],
    [192, 13481, 18170, 797],
    [186, 13385, 18254, 816],
    [179, 13289, 18337, 835],
    [173, 13193, 18420, 854],
    [167, 13097, 18502, 874],
    [161, 13001, 18584, 894],
    [156, 12905, 18665, 914],
    [150, 12809, 18746, 935],
    [145, 12714, 18826, 956],
    [140, 12618, 18905, 977],
    [135, 12522, 18985, 999],
    [130, 12427, 19063, 1020],
    [125, 12331, 19141, 1043],
    [120, 12236, 19219, 1066],
    [116, 12140, 19295, 1089],
    [111, 12045, 19372, 1112],
    [107, 11950, 19447, 1136],
    [103, 11855, 19522, 1160],
    [99, 11760, 19597, 1184],
    [95, 11665, 19671, 1209],
    [91, 11571, 19744, 1234],
    [87, 11476, 19816, 1260],
    [84, 11382, 19888, 1286],
    [80, 11288, 19959, 1312],
    [77, 11194, 20030, 1339],
    [73, 11100, 20100, 1366],
    [70, 11007, 20169, 1394],
    [67, 10913, 20238, 1422],
    [64, 10820, 20306, 1450],
    [61, 10727, 20373, 1479],
    [58, 10635, 20439, 1508],
    [56, 10542, 20505, 1537],
    [53, 10450, 20570, 1567],
    [51, 10358, 20634, 1598],
    [48, 10266, 20698, 1628],
    [46, 10174, 20760, 1660],
    [44, 10083, 20822, 1691],
    [41, 9992, 20884, 1723],
    [39, 9901, 20944, 1756],
    [37, 9811, 21004, 1789],
    [35, 9720, 21063, 1822],
    [33, 9630, 21121, 1856],
    [32, 9541, 21178, 1890],
    [30, 9451, 21235, 1924],
    [28, 9362, 21290, 1959],
    [27, 9273, 21345, 1995],
    [25, 9185, 21399, 2031],
    [24, 9097, 21452, 2067],
    [22, 9009, 21505, 2104],
    [21, 8922, 21556, 2141],
    [19, 8834, 21607, 2179],
    [18, 8748, 21657, 2217],
    [17, 8661, 21706, 2256],
    [16, 8575, 21754, 2295],
    [15, 8489, 21801, 2334],
    [14, 8404, 21848, 2374],
    [13, 8319, 21893, 2415],
    [12, 8234, 21938, 2456],
    [11, 8150, 21982, 2497],
    [10, 8066, 22025, 2539],
    [9, 7983, 22066, 2582],
    [9, 7900, 22107, 2624],
    [8, 7817, 22148, 2668],
    [7, 7735, 22187, 2712],
    [7, 7653, 22225, 2756],
    [6, 7571, 22262, 2801],
    [5, 7490, 22299, 2846],
    [5, 7409, 22334, 2892],
    [4, 7329, 22369, 2938],
    [4, 7249, 22402, 2985],
    [3, 7170, 22435, 3032],
    [3, 7091, 22467, 3079],
    [3, 7012, 22498, 3128],
    [2, 6934, 22527, 3176],
    [2, 6856, 22556, 3225],
    [2, 6779, 22584, 3275],
    [1, 6702, 22611, 3325],
    [1, 6626, 22637, 3376],
    [1, 6550, 22662, 3427],
    [1, 6475, 22686, 3479],
    [0, 6400, 22709, 3531],
    [0, 6325, 22731, 3584],
    [0, 6251, 22752, 3637],
    [0, 6177, 22772, 3691],
    [0, 6104, 22791, 3745],
    [0, 6032, 22809, 3799],
    [0, 5959, 22826, 3855],
    [-1, 5888, 22842, 3910],
    [-1, 5817, 22857, 3967],
    [-1, 5746, 22872, 4023],
    [-1, 5676, 22885, 4081],
    [-1, 5606, 22897, 4138],
    [-1, 5536, 22908, 4197],
    [-1, 5468, 22918, 4255],
    [-1, 5399, 22927, 4315],
    [-1, 5332, 22935, 4374],
    [-1, 5264, 22942, 4435],
    [-1, 5197, 22948, 4495],
    [-1, 5131, 22953, 4557],
    [-1, 5065, 22957, 4619],
    [-1, 5000, 22960, 4681],
    [-1, 4935, 22962, 4744],
    [-1, 4871, 22963, 4807],
];

/// Which ADSR phase a voice is in. `Stopped` is not a phase the generator runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    Attack,
    Decay,
    Sustain,
    Release,
    Stopped,
}

/// One phase's cached generator inputs, PCSX2 `V_ADSR::UpdateCache`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PhaseSpec {
    decrease: bool,
    exponential: bool,
    shift: u8,
    step: i32,
    target: i32,
}

/// The SPU2 ADSR generator over one voice.
///
/// Built from the two raw registers, so the sound driver's keep/override masks
/// are applied before this sees them; this type never edits a register, it
/// only runs one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Envelope {
    attack: PhaseSpec,
    decay: PhaseSpec,
    sustain: PhaseSpec,
    release: PhaseSpec,
    phase: Phase,
    counter: u32,
    value: i32,
}

impl Envelope {
    /// Install `ADSR1`/`ADSR2` and key on: phase attack, counter and level zero.
    pub fn key_on(adsr1: u16, adsr2: u16) -> Self {
        let fields = Adsr::decode(adsr1, adsr2);
        let sustain_step = 7 - i32::from(fields.sustain_step);
        Self {
            attack: PhaseSpec {
                decrease: false,
                exponential: fields.attack_mode != 0,
                shift: fields.attack_shift,
                step: 7 - i32::from(fields.attack_step),
                target: ENVELOPE_MAX,
            },
            decay: PhaseSpec {
                decrease: true,
                exponential: true,
                shift: fields.decay_shift,
                step: -8,
                // `((adsr1 & 0xF) + 1) * 0x800`, which the reader already split.
                target: fields.sustain_level as i32,
            },
            sustain: PhaseSpec {
                decrease: fields.sustain_down != 0,
                exponential: fields.sustain_mode != 0,
                shift: fields.sustain_shift,
                // A decreasing sustain step is the bitwise complement, so
                // fields 0..3 give -8, -7, -6, -5 against +7, +6, +5, +4.
                step: if fields.sustain_down != 0 {
                    !sustain_step
                } else {
                    sustain_step
                },
                target: 0,
            },
            release: PhaseSpec {
                decrease: true,
                exponential: fields.release_mode != 0,
                shift: fields.release_shift,
                step: -8,
                target: 0,
            },
            phase: Phase::Attack,
            counter: 0,
            value: 0,
        }
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    /// Current level, `0..=0x7FFF`.
    pub fn level(&self) -> i32 {
        self.value
    }
    pub fn stopped(&self) -> bool {
        self.phase == Phase::Stopped
    }
    /// Key off: enter release from wherever the envelope is.
    pub fn key_off(&mut self) {
        if self.phase != Phase::Stopped {
            self.phase = Phase::Release;
            self.counter = 0;
        }
    }
    /// Force the voice off, which is what an end block without a repeat does.
    pub fn stop(&mut self) {
        self.phase = Phase::Stopped;
        self.value = 0;
    }
    /// One output sample of envelope. Returns false once the voice is finished.
    #[inline]
    pub fn tick(&mut self) -> bool {
        let spec = match self.phase {
            Phase::Attack => &self.attack,
            Phase::Decay => &self.decay,
            Phase::Sustain => &self.sustain,
            Phase::Release => &self.release,
            Phase::Stopped => {
                self.value = 0;
                return false;
            }
        };
        let mut counter_increment = 0x8000u32 >> (i32::from(spec.shift) - 11).max(0);
        let mut level_increment = spec.step << (11 - i32::from(spec.shift)).max(0);
        if spec.exponential {
            if !spec.decrease && self.value > 0x6000 {
                counter_increment >>= 2;
            }
            if spec.decrease {
                level_increment = i32::from(((level_increment * self.value) >> 15) as i16);
            }
        }
        self.counter += counter_increment.max(1);
        if self.counter >= 0x8000 {
            self.counter = 0;
            self.value = (self.value + level_increment).clamp(0, ENVELOPE_MAX);
        }
        if self.phase == Phase::Sustain {
            // Sustain holds until key-off or silence, whatever its target says.
            if self.value == 0 {
                self.phase = Phase::Stopped;
                return false;
            }
            return true;
        }
        let reached = if spec.decrease {
            self.value <= spec.target
        } else {
            self.value >= spec.target
        };
        if reached {
            self.phase = match self.phase {
                Phase::Attack => Phase::Decay,
                Phase::Decay => Phase::Sustain,
                Phase::Sustain | Phase::Release | Phase::Stopped => Phase::Stopped,
            };
        }
        if self.phase == Phase::Stopped {
            self.value = 0;
            return false;
        }
        true
    }
}

/// The register set one key-on installs, already resolved by the sound driver.
///
/// `body_bank`/`body_start` name the block chain rather than borrowing it, so a
/// voice outlives any one borrow of the bank set; the mixer hands the slice in
/// at render time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceKeyOn {
    /// Index into the [`crate::bank::SeBankSet`].
    pub body_bank: usize,
    /// Byte offset of the chain's first block inside that bank's bytes.
    pub body_start: usize,
    /// SPU2 pitch register: the sample plays at `48000 * pitch / 0x1000` Hz.
    pub pitch: u16,
    pub adsr1: u16,
    pub adsr2: u16,
    /// The driver's `VOLL`/`VOLR`, each `0..=0x3FFF`.
    pub voll: i16,
    pub volr: i16,
    /// The voice record's reverb flag is set: this voice also contributes to its
    /// physical core's wet bus. The dry VMIXL/R route remains enabled.
    pub wet: bool,
}

/// A running SPU2 voice.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Voice {
    key: VoiceKeyOn,
    envelope: Envelope,
    /// Block index of the next block to decode, relative to `body_start`.
    next_block: usize,
    /// Repeat address in blocks. Key-on initializes it to the chain start; a loop-start marker
    /// replaces it with its own address.
    repeat_block: usize,
    state: adpcm::State,
    fifo: [i16; FIFO],
    /// Samples decoded into `fifo`, monotonically increasing.
    written: usize,
    /// Read cursor in the same sample space.
    read: usize,
    /// 12-bit sample-position fraction.
    sp: u32,
    ended: bool,
}

pub(crate) fn fold_u64(word: &mut dyn FnMut(u32), value: u64) {
    word(value as u32);
    word((value >> 32) as u32);
}

pub(crate) fn fold_usize(word: &mut dyn FnMut(u32), value: usize) {
    fold_u64(word, value as u64);
}

impl VoiceKeyOn {
    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        fold_usize(word, self.body_bank);
        fold_usize(word, self.body_start);
        for value in [
            self.pitch as u32,
            self.adsr1 as u32,
            self.adsr2 as u32,
            self.voll as u32,
            self.volr as u32,
        ] {
            word(value);
        }
        // Preserve existing dry-only checkpoint words. Wet is a new future
        // routing fact; its tagged suffix cannot be an ADSR boolean field.
        if self.wet {
            word(0x5745_5431);
        }
    }
}

impl Envelope {
    fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        for spec in [self.attack, self.decay, self.sustain, self.release] {
            for value in [
                u32::from(spec.decrease),
                u32::from(spec.exponential),
                spec.shift as u32,
                spec.step as u32,
                spec.target as u32,
            ] {
                word(value);
            }
        }
        word(match self.phase {
            Phase::Attack => 0,
            Phase::Decay => 1,
            Phase::Sustain => 2,
            Phase::Release => 3,
            Phase::Stopped => 4,
        });
        word(self.counter);
        word(self.value as u32);
    }
}

impl Voice {
    /// All mutable decoder, interpolation and envelope state deciding future
    /// samples. Immutable body bytes are qualified by the owning source hash.
    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        self.key.fold_future(word);
        self.envelope.fold_future(word);
        fold_usize(word, self.next_block);
        fold_usize(word, self.repeat_block);
        word(match self.state.mode() {
            adpcm::Mode::Strict => 0,
            adpcm::Mode::Hardware => 1,
            adpcm::Mode::LegacyReference => 2,
        });
        let (first, second) = self.state.history();
        word(first as u32);
        word(second as u32);
        for sample in self.fifo {
            word(sample as u32);
        }
        fold_usize(word, self.written);
        fold_usize(word, self.read);
        word(self.sp);
        word(u32::from(self.ended));
    }
    pub fn key_on(key: VoiceKeyOn) -> Self {
        Self {
            key: VoiceKeyOn {
                pitch: key.pitch.min(PITCH_MAX),
                ..key
            },
            envelope: Envelope::key_on(key.adsr1, key.adsr2),
            next_block: 0,
            repeat_block: 0,
            state: adpcm::State::new(adpcm::Mode::Hardware),
            fifo: [0; FIFO],
            written: 0,
            read: 0,
            sp: 0,
            ended: false,
        }
    }
    pub fn key(&self) -> &VoiceKeyOn {
        &self.key
    }
    pub fn envelope(&self) -> &Envelope {
        &self.envelope
    }
    pub fn finished(&self) -> bool {
        self.envelope.stopped()
    }
    /// Block the next decode will read, for tests and reports.
    pub fn next_block(&self) -> usize {
        self.next_block
    }
    /// Retune a live voice, which is what the driver's per-frame pitch dirty
    /// bit does.
    pub fn set_pitch(&mut self, pitch: u16) {
        self.key.pitch = pitch.min(PITCH_MAX);
    }
    /// Rewrite a live voice's stereo volume: the level dirty bit.
    pub fn set_volume(&mut self, voll: i16, volr: i16) {
        self.key.voll = voll;
        self.key.volr = volr;
    }
    pub fn key_off(&mut self) {
        self.envelope.key_off();
    }
    pub fn stop(&mut self) {
        self.envelope.stop();
    }
    /// Decode blocks until `read + 4` samples are available, or the chain ends.
    #[inline]
    fn fill(&mut self, body: &[u8]) {
        if self.written < self.read + 4 {
            self.decode(body);
        }
    }
    fn decode(&mut self, body: &[u8]) {
        while self.written < self.read + 4 {
            if self.ended {
                // Past a non-repeating end there is nothing left to read.
                for index in self.written..self.read + 4 {
                    self.fifo[index % FIFO] = 0;
                }
                self.written = self.read + 4;
                return;
            }
            let start = self.next_block * BLOCK_BYTES;
            let Some(bytes) = body
                .get(start..start.saturating_add(BLOCK_BYTES))
                .and_then(|slice| <&[u8; BLOCK_BYTES]>::try_from(slice).ok())
            else {
                self.ended = true;
                self.envelope.stop();
                continue;
            };
            // A decoded block writes every sample; a refused one is never read.
            let mut block = [0i16; BLOCK_SAMPLES];
            let Ok(header) = adpcm::decode_block(bytes, &mut self.state, &mut block) else {
                self.ended = true;
                self.envelope.stop();
                continue;
            };
            if header.flags.loop_start() {
                // Each marker copies its own address into the repeat register.
                self.repeat_block = self.next_block;
            }
            for (index, sample) in block.iter().enumerate() {
                self.fifo[(self.written + index) % FIFO] = *sample;
            }
            self.written += BLOCK_SAMPLES;
            if header.flags.loop_end() {
                if header.flags.loop_repeat() {
                    self.next_block = self.repeat_block;
                } else {
                    // psx-spx: the voice switches off and its envelope is zeroed.
                    self.ended = true;
                    self.envelope.stop();
                }
            } else {
                self.next_block += 1;
            }
        }
    }
    /// One output sample, before the stereo volume. `None` once finished.
    #[inline]
    fn sample(&mut self, body: &[u8]) -> Option<i32> {
        if self.envelope.stopped() {
            return None;
        }
        self.fill(body);
        let phase = ((self.sp & 0x0ff0) >> 4) as usize;
        let taps = GAUSS_TABLE[phase & 0xff];
        let mut value = 0i32;
        for (index, tap) in taps.iter().enumerate() {
            let sample = self.fifo[(self.read + index) % FIFO];
            value += (i32::from(*tap) * i32::from(sample)) >> 15;
        }
        self.envelope.tick();
        let value = (self.envelope.level() * value) >> 15;
        self.sp += u32::from(self.key.pitch);
        self.read += (self.sp >> 12) as usize;
        self.sp &= 0xfff;
        Some(value)
    }
    /// Render into an interleaved stereo accumulator, adding to what is there.
    ///
    /// `out` is caller-owned and its length must be even. Nothing is allocated
    /// and nothing is read from disc; `body` is the bank slice the mixer
    /// resolved from [`VoiceKeyOn::body_bank`]. Returns the frames rendered,
    /// which is short only when the voice finished inside the block.
    pub fn render_into(&mut self, body: &[u8], out: &mut [i32]) -> usize {
        self.render_into_buses(body, out, None)
    }

    /// One sample advance supplies both routes. The mixer owns equally
    /// sized preallocated buffers; a second render would advance the decoder
    /// and envelope twice and produce the wrong wet signal. `wet`, when
    /// given, is as long as `out`.
    pub(crate) fn render_into_buses(
        &mut self,
        body: &[u8],
        out: &mut [i32],
        wet: Option<&mut [i32]>,
    ) -> usize {
        let left = i32::from(volume_register(self.key.voll));
        let right = i32::from(volume_register(self.key.volr));
        let mut frames = 0;
        // Sampling never changes the route or the volumes, so each route
        // runs its own loop.
        match wet.filter(|_| self.key.wet) {
            Some(wet) => {
                let wet = wet.as_chunks_mut::<2>().0;
                for (frame, wet) in out.as_chunks_mut::<2>().0.iter_mut().zip(wet) {
                    let Some(value) = self.sample(body) else {
                        break;
                    };
                    let stereo = [(left * value) >> 15, (right * value) >> 15];
                    frame[0] += stereo[0];
                    frame[1] += stereo[1];
                    wet[0] += stereo[0];
                    wet[1] += stereo[1];
                    frames += 1;
                }
            }
            None => {
                for frame in out.as_chunks_mut::<2>().0 {
                    let Some(value) = self.sample(body) else {
                        break;
                    };
                    let stereo = [(left * value) >> 15, (right * value) >> 15];
                    frame[0] += stereo[0];
                    frame[1] += stereo[1];
                    frames += 1;
                }
            }
        }
        frames
    }
}

/// The value the SPU2 actually multiplies by for a driver `VOLL`/`VOLR`.
///
/// In fixed-volume mode the register holds half the volume, so the applied
/// value is the sign-extended register doubled. The driver never sets the
/// sweep bit, so this is the whole story for these voices.
pub fn volume_register(value: i16) -> i16 {
    value.wrapping_shl(1)
}

/// The rate a pitch register plays a sample at, for reports and tests.
pub fn pitch_to_hz(pitch: u16) -> u32 {
    (u32::from(pitch) * SPU2_OUTPUT_RATE) / PITCH_UNITY
}

#[cfg(test)]
#[path = "../tests/unit/voice/tests.rs"]
mod tests;
