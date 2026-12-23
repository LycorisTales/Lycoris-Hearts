//! Mod feature `kh2-combo`'s sound clips: a bank of clips the mod supplies,
//! and the player that mixes the clips the engine requests into the effects
//! bus, so the Effects volume applies. A placed clip sounds at the left
//! and right gains the engine gives it.
//!
//! Bank layout (little endian): `KH2SND01`, a clip count, then per clip its
//! key, channels (1 or 2), flags, two reserved bytes, sample rate, volume,
//! random pitch low and high (f32), frame count and the clip's samples:
//! - no flag: the interleaved 16-bit samples;
//! - flag bit 0: an earlier clip's samples, named by its key;
//! - flag bit 1: MS ADPCM: block size, frames per block and pair count
//!   (u16), the coefficient pairs (i16), the blocks' length (u32) and the
//!   blocks; with flag bit 3 the blocks' length (u32), their stored length
//!   (u32) and the blocks deflated. With flag bit 2 as well the clip is
//!   decoded the first time it plays, else when the bank is read.
use lycoris_engine::world::audio::{Kh2Sound, Kh2Voices};
use lycoris_formats::ms_adpcm;
use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, OnceLock, PoisonError, RwLock},
};

const MAGIC: &[u8; 8] = b"KH2SND01";
const SHARED: u8 = 1;
const ADPCM: u8 = 2;
const ON_USE: u8 = 4;
const DEFLATED: u8 = 8;
/// Clips sounding at once; a clip past them is dropped.
const VOICES: usize = 64;
/// Clips that may start in one frame (two Runs); later ones are dropped.
const STARTS_PER_FRAME: u32 = 25;
/// Voice slots a motion owner holds its clips in.
const SLOTS: usize = 8;
/// A held clip whose owner's motion starts anew fades over this many
/// ticks of the sound driver's free-running clock, at this many a second,
/// from a full level of `FADE_FULL`.
const FADE_TICKS: u64 = 10;
const DRIVER_RATE: u64 = 240;
const FADE_FULL: i32 = 0x3fff;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// A clip's samples: decoded, or MS ADPCM blocks (deflated or not)
/// decoded once on demand.
#[derive(Debug)]
struct Samples {
    encoded: Option<Encoded>,
    decoded: OnceLock<Arc<[i16]>>,
}

#[derive(Debug)]
struct Encoded {
    format: ms_adpcm::Format,
    /// The blocks' own length, and whether `stored` is them deflated.
    length: usize,
    deflated: bool,
    stored: Box<[u8]>,
}

impl Encoded {
    fn decode(&self, channels: u8) -> io::Result<Vec<i16>> {
        if !self.deflated {
            return self.format.decode(&self.stored, channels);
        }
        use std::io::Read;
        let mut body = Vec::with_capacity(self.length);
        flate2::read::DeflateDecoder::new(&self.stored[..])
            .take(self.length as u64)
            .read_to_end(&mut body)?;
        if body.len() != self.length {
            return Err(invalid("a deflated clip is cut short"));
        }
        self.format.decode(&body, channels)
    }
}

#[derive(Debug, Clone)]
pub struct Clip {
    pub channels: u8,
    pub rate: u32,
    pub volume: f32,
    pub pitch: (f32, f32),
    samples: Arc<Samples>,
}

impl PartialEq for Clip {
    fn eq(&self, other: &Self) -> bool {
        self.channels == other.channels
            && self.rate == other.rate
            && self.volume == other.volume
            && self.pitch == other.pitch
            && self.samples() == other.samples()
    }
}

impl Clip {
    /// The interleaved frames, decoded the first time they are asked for; a
    /// clip that does not decode is silent.
    pub fn samples(&self) -> &Arc<[i16]> {
        self.samples.decoded.get_or_init(|| {
            let Some(encoded) = &self.samples.encoded else {
                return Arc::from([]);
            };
            encoded
                .decode(self.channels)
                .map(Arc::from)
                .unwrap_or_else(|_| Arc::from([]))
        })
    }

    /// Whether the samples are decoded yet.
    pub fn decoded(&self) -> bool {
        self.samples.decoded.get().is_some()
    }

    fn frames(&self) -> usize {
        self.samples().len() / usize::from(self.channels.max(1))
    }

    /// Frame `at` (fractional) as a stereo pair, linearly interpolated.
    fn sample(&self, at: f64) -> [f32; 2] {
        let samples = self.samples();
        let frames = samples.len() / usize::from(self.channels.max(1));
        let index = at as usize;
        let fraction = (at - index as f64) as f32;
        let frame = |i: usize| -> [f32; 2] {
            if i >= frames {
                return [0.0; 2];
            }
            if self.channels == 2 {
                [f32::from(samples[2 * i]), f32::from(samples[2 * i + 1])]
            } else {
                let value = f32::from(samples[i]);
                [value, value]
            }
        };
        let (a, b) = (frame(index), frame(index + 1));
        [
            a[0] + (b[0] - a[0]) * fraction,
            a[1] + (b[1] - a[1]) * fraction,
        ]
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bank {
    clips: BTreeMap<u32, Arc<Clip>>,
}

impl Bank {
    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        if bytes.get(..8) != Some(MAGIC) {
            return Err(invalid("not a KH2 sound bank"));
        }
        let mut at = 8;
        let mut take = |n: usize| -> io::Result<&[u8]> {
            let slice = bytes
                .get(at..at + n)
                .ok_or_else(|| invalid("the KH2 sound bank is cut short"))?;
            at += n;
            Ok(slice)
        };
        let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let short = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]);
        let count = word(take(4)?);
        let mut clips = BTreeMap::new();
        for _ in 0..count {
            let key = word(take(4)?);
            let head = take(4)?;
            let (channels, flags) = (head[0], head[1]);
            if !(1..=2).contains(&channels) {
                return Err(invalid(format!("clip {key} has {channels} channels")));
            }
            if flags & !(SHARED | ADPCM | ON_USE | DEFLATED) != 0
                || flags & SHARED != 0 && flags != SHARED
            {
                return Err(invalid(format!("clip {key} has flags {flags:#x}")));
            }
            let rate = word(take(4)?);
            let volume = f32::from_bits(word(take(4)?));
            let low = f32::from_bits(word(take(4)?));
            let high = f32::from_bits(word(take(4)?));
            let frames = word(take(4)?) as usize;
            let samples = if flags & SHARED != 0 {
                let first = word(take(4)?);
                let shared: &Arc<Clip> = clips
                    .get(&first)
                    .ok_or_else(|| invalid(format!("clip {key} shares missing clip {first}")))?;
                if shared.channels != channels || shared.frames() != frames {
                    return Err(invalid(format!("clip {key} does not match clip {first}")));
                }
                shared.samples.clone()
            } else if flags & ADPCM != 0 {
                let block = short(take(2)?);
                let per_block = short(take(2)?);
                let pairs = usize::from(short(take(2)?));
                let coefs = take(pairs * 4)?
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| {
                        (
                            i16::from_le_bytes([c[0], c[1]]),
                            i16::from_le_bytes([c[2], c[3]]),
                        )
                    })
                    .collect();
                let length = word(take(4)?) as usize;
                let deflated = flags & DEFLATED != 0;
                let stored = if deflated {
                    word(take(4)?) as usize
                } else {
                    length
                };
                let format = ms_adpcm::Format {
                    block,
                    per_block,
                    coefs,
                };
                if format.frames(length, channels) != frames {
                    return Err(invalid(format!("clip {key} has a bad frame count")));
                }
                Arc::new(Samples {
                    encoded: Some(Encoded {
                        format,
                        length,
                        deflated,
                        stored: take(stored)?.into(),
                    }),
                    decoded: OnceLock::new(),
                })
            } else {
                let data = take(frames * usize::from(channels) * 2)?;
                let decoded: Arc<[i16]> = data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| i16::from_le_bytes(*pair))
                    .collect();
                Arc::new(Samples {
                    encoded: None,
                    decoded: OnceLock::from(decoded),
                })
            };
            if rate == 0 || !volume.is_finite() || !(low > 0.0 && high >= low) {
                return Err(invalid(format!(
                    "clip {key} has a bad rate, volume or pitch"
                )));
            }
            let clip = Clip {
                channels,
                rate,
                volume,
                pitch: (low, high),
                samples,
            };
            if flags & ON_USE == 0 {
                clip.samples();
            }
            clips.insert(key, Arc::new(clip));
        }
        Ok(Self { clips })
    }

    pub fn len(&self) -> usize {
        self.clips.len()
    }

    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }

    pub fn clip(&self, key: u32) -> Option<&Arc<Clip>> {
        self.clips.get(&key)
    }
}

static INSTALLED: RwLock<Option<Arc<Bank>>> = RwLock::new(None);

/// The bank the loaded mods supply; `None` removes it.
pub fn install(bank: Option<Arc<Bank>>) {
    *INSTALLED.write().unwrap_or_else(PoisonError::into_inner) = bank;
}

fn installed() -> Option<Arc<Bank>> {
    INSTALLED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[derive(Debug, Clone)]
struct Playing {
    clip: Arc<Clip>,
    at: f64,
    step: f64,
    /// Its left and right gains.
    gain: [f32; 2],
    /// The handle a voice slot holds it by.
    serial: u64,
    /// Silent while its owner is stopped.
    muted: bool,
    /// The driver tick it began fading out in.
    fading: Option<u64>,
}

/// A fade's level once `crossed` driver ticks have passed since it began:
/// each tick steps it down by a tenth of full (rounded toward zero), heard
/// from the tick after; the tenth tick keys it off.
fn fade_level(crossed: u64) -> f32 {
    match crossed {
        0..=1 => 1.0,
        c if c < FADE_TICKS => {
            let step = FADE_FULL / FADE_TICKS as i32;
            (FADE_FULL - (c - 1) as i32 * step) as f32 / FADE_FULL as f32
        }
        _ => 0.0,
    }
}

/// A motion owner's voice slots: each the handle and clip it holds.
type Slots = [Option<(u64, u32)>; SLOTS];

/// Requested clips waiting for their tick, and the clips sounding.
#[derive(Debug, Clone, Default)]
pub struct Player {
    pending: Vec<(u64, Kh2Sound)>,
    /// The voice slot records each submitted Run gave, waiting for its tick.
    pending_voices: Vec<(u64, Kh2Voices)>,
    playing: Vec<Playing>,
    /// Each motion owner's voice slots.
    slots: BTreeMap<u32, Slots>,
    /// The last handle given out.
    serial: u64,
    /// The frame clips last started in and how many did.
    started: (u64, u32),
    /// Output frames mixed so far: the sound driver's free-running clock.
    clock: u64,
    /// The driver tick the block being mixed begins in.
    driver_tick: u64,
}

impl Player {
    /// Clips requested by the Run of `tick` and its motion owners' voice
    /// slots.
    pub fn submit(&mut self, tick: u64, sounds: &[Kh2Sound], voices: &[Kh2Voices]) {
        // A clip decoded on first use decodes here, on the playback worker
        // as its request arrives, not while a block is mixed.
        if let Some(bank) = installed() {
            for sound in sounds {
                if let Some(clip) = bank.clip(sound.clip) {
                    clip.samples();
                }
            }
        }
        self.pending
            .extend(sounds.iter().map(|sound| (tick, *sound)));
        self.pending_voices
            .extend(voices.iter().map(|voices| (tick, *voices)));
    }

    /// Starts the clips due by `tick` (none while `tick` is `None`, a held
    /// Run) and adds one block of `out_rate` stereo frames into every block
    /// of `effects`.
    pub fn render(&mut self, tick: Option<u64>, out_rate: u32, effects: &mut [&mut [i16]]) {
        let rate = u64::from(out_rate.max(1));
        let frames = effects
            .iter()
            .map(|block| block.len() / 2)
            .min()
            .unwrap_or(0);
        let start = self.clock;
        self.driver_tick = start * DRIVER_RATE / rate;
        self.clock += frames as u64;
        if let Some(tick) = tick {
            self.run_due(tick, out_rate);
        }
        if self.playing.is_empty() {
            return;
        }
        let mut mix = vec![[0f32; 2]; frames];
        for playing in &mut self.playing {
            let gain = if playing.muted {
                [0.0; 2]
            } else {
                playing.gain.map(|g| g * playing.clip.volume)
            };
            for (i, frame) in mix.iter_mut().enumerate() {
                let level = playing.fading.map_or(1.0, |from| {
                    fade_level(((start + i as u64) * DRIVER_RATE / rate).saturating_sub(from))
                });
                let value = playing.clip.sample(playing.at);
                frame[0] += value[0] * gain[0] * level;
                frame[1] += value[1] * gain[1] * level;
                playing.at += playing.step;
            }
        }
        let next = self.clock * DRIVER_RATE / rate;
        self.playing.retain(|playing| {
            (playing.at as usize) < playing.clip.frames()
                && playing
                    .fading
                    .is_none_or(|from| next.saturating_sub(from) < FADE_TICKS)
        });
        add_into(&mix, effects);
    }

    /// The Runs due by `tick`, each in turn: owners whose motion started
    /// anew fade their held clips out and free their slots, the Run's clips
    /// start, then each owner's held clips follow it (or fall silent while
    /// it is stopped) and the slots of clips that ended free.
    fn run_due(&mut self, tick: u64, out_rate: u32) {
        let mut runs: Vec<u64> = self
            .pending
            .iter()
            .map(|&(t, _)| t)
            .chain(self.pending_voices.iter().map(|&(t, _)| t))
            .filter(|&t| t <= tick)
            .collect();
        runs.sort_unstable();
        runs.dedup();
        if runs.is_empty() {
            return;
        }
        let bank = installed();
        for run in runs {
            let voices: Vec<Kh2Voices> = self
                .pending_voices
                .iter()
                .filter(|&&(t, _)| t == run)
                .map(|&(_, voices)| voices)
                .collect();
            for owner in voices.iter().filter(|v| v.restarted).map(|v| v.owner) {
                self.stop_owner(owner);
            }
            let sounds: Vec<Kh2Sound> = self
                .pending
                .iter()
                .filter(|&&(t, _)| t == run)
                .map(|&(_, sound)| sound)
                .collect();
            for sound in sounds {
                if let Some(clip) = bank.as_ref().and_then(|bank| bank.clip(sound.clip)) {
                    self.start(clip.clone(), sound, out_rate, tick / 2);
                }
            }
            for voices in &voices {
                self.follow(voices);
            }
        }
        self.pending.retain(|&(t, _)| t > tick);
        self.pending_voices.retain(|&(t, _)| t > tick);
    }

    /// `owner`'s motion started anew: its held clips fade out and its slots
    /// free.
    fn stop_owner(&mut self, owner: u32) {
        let Some(slots) = self.slots.get_mut(&owner) else {
            return;
        };
        for (serial, _) in slots.iter_mut().filter_map(Option::take) {
            if let Some(playing) = self.playing.iter_mut().find(|p| p.serial == serial) {
                playing.fading.get_or_insert(self.driver_tick);
            }
        }
    }

    /// An owner's held clips follow it, or fall silent while it is
    /// stopped; the slots of clips that ended free.
    fn follow(&mut self, voices: &Kh2Voices) {
        let Some(slots) = self.slots.get_mut(&voices.owner) else {
            return;
        };
        for slot in slots.iter_mut() {
            let Some((serial, _)) = *slot else {
                continue;
            };
            let Some(playing) = self.playing.iter_mut().find(|p| p.serial == serial) else {
                *slot = None;
                continue;
            };
            if voices.stopped {
                playing.muted = true;
            } else {
                playing.gain = voices.gain;
                playing.muted = false;
            }
        }
    }

    /// Starts a clip in frame `frame`, unless the frame's starts or the
    /// voices are used up. A clip an owner holds does not start while the
    /// owner holds the same clip; it takes the owner's last free slot, and
    /// with none free plays unheld.
    fn start(&mut self, clip: Arc<Clip>, sound: Kh2Sound, out_rate: u32, frame: u64) {
        let slot = match sound.owner {
            Some(owner) => {
                let slots = self.slots.entry(owner).or_default();
                if slots.iter().flatten().any(|&(_, held)| held == sound.clip) {
                    return;
                }
                slots.iter().rposition(Option::is_none).map(|k| (owner, k))
            }
            None => None,
        };
        if self.started.0 != frame {
            self.started = (frame, 0);
        }
        if self.started.1 >= STARTS_PER_FRAME || self.playing.len() >= VOICES {
            return;
        }
        self.started.1 += 1;
        self.serial += 1;
        let serial = self.serial;
        if let Some((owner, k)) = slot
            && let Some(slots) = self.slots.get_mut(&owner)
        {
            slots[k] = Some((serial, sound.clip));
        }
        let (low, high) = clip.pitch;
        let pitch = f64::from(low)
            + f64::from(high - low) * (f64::from(sound.random) / f64::from(u32::MAX));
        let step = f64::from(clip.rate) * pitch / f64::from(out_rate.max(1));
        self.playing.push(Playing {
            clip,
            at: 0.0,
            step,
            gain: sound.gain.unwrap_or([1.0; 2]),
            serial,
            muted: false,
            fading: None,
        });
    }

    pub fn is_idle(&self) -> bool {
        self.pending.is_empty() && self.pending_voices.is_empty() && self.playing.is_empty()
    }
}

/// Adds `mix` into every block, saturating.
fn add_into(mix: &[[f32; 2]], blocks: &mut [&mut [i16]]) {
    for block in blocks.iter_mut() {
        for (frame, value) in block.as_chunks_mut::<2>().0.iter_mut().zip(mix) {
            for (sample, add) in frame.iter_mut().zip(value) {
                let sum = f32::from(*sample) + add.round();
                *sample = sum.clamp(-32768.0, 32767.0) as i16;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank_bytes() -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&500_035u32.to_le_bytes());
        b.extend_from_slice(&[1, 0, 0, 0]);
        b.extend_from_slice(&24_000u32.to_le_bytes());
        b.extend_from_slice(&0.5f32.to_bits().to_le_bytes());
        b.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        b.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        b.extend_from_slice(&3u32.to_le_bytes());
        for sample in [1000i16, 2000, 3000] {
            b.extend_from_slice(&sample.to_le_bytes());
        }
        b
    }

    /// A half-rate mono clip at half volume plays both channels, each source
    /// frame spread over two output frames, and starts on its own tick.
    #[test]
    fn clips_start_on_their_tick_and_play_at_their_rate_and_volume() {
        let bank = Bank::parse(&bank_bytes()).unwrap();
        assert_eq!(bank.len(), 1);
        install(Some(Arc::new(bank)));
        let mut player = Player::default();
        let sound = Kh2Sound {
            clip: 500_035,
            random: 0,
            gain: None,
            owner: None,
        };
        player.submit(5, &[sound], &[]);
        let mut effects = vec![0i16; 16];
        player.render(Some(4), 48_000, &mut [&mut effects[..]]);
        assert!(effects.iter().all(|s| *s == 0));
        player.render(Some(5), 48_000, &mut [&mut effects[..]]);
        assert_eq!(
            effects,
            vec![
                500, 500, 750, 750, 1000, 1000, 1250, 1250, 1500, 1500, 750, 750, 0, 0, 0, 0
            ]
        );
        assert!(player.is_idle());
        install(None);
    }

    #[test]
    fn starts_are_held_to_25_a_frame_and_64_at_once() {
        let bank = Bank::parse(&bank_bytes()).unwrap();
        let clip = bank.clip(500_035).unwrap().clone();
        let sound = Kh2Sound {
            clip: 500_035,
            random: 0,
            gain: Some([0.5, 0.25]),
            owner: None,
        };
        let mut player = Player::default();
        for _ in 0..30 {
            player.start(clip.clone(), sound, 48_000, 0);
        }
        assert_eq!(player.playing.len(), 25);
        for frame in 1..4 {
            for _ in 0..30 {
                player.start(clip.clone(), sound, 48_000, frame);
            }
        }
        assert_eq!(player.playing.len(), 64);
        // Each plays at the gains it was given.
        assert_eq!(player.playing[0].gain, [0.5, 0.25]);
    }

    /// A long clip (one second at 24 kHz) under key 500_036.
    fn long_bank() -> Bank {
        let mut b = MAGIC.to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&500_036u32.to_le_bytes());
        b.extend_from_slice(&[1, 0, 0, 0]);
        b.extend_from_slice(&24_000u32.to_le_bytes());
        for value in [1.0f32, 1.0, 1.0] {
            b.extend_from_slice(&value.to_bits().to_le_bytes());
        }
        b.extend_from_slice(&24_000u32.to_le_bytes());
        for _ in 0..24_000 {
            b.extend_from_slice(&1000i16.to_le_bytes());
        }
        Bank::parse(&b).unwrap()
    }

    #[test]
    fn held_clips_take_one_slot_per_clip_follow_their_owner_and_fade_on_a_new_motion() {
        let bank = long_bank();
        let clip = bank.clip(500_036).unwrap().clone();
        let sound = Kh2Sound {
            clip: 500_036,
            random: 0,
            gain: Some([1.0; 2]),
            owner: Some(7),
        };
        let mut player = Player::default();
        player.start(clip.clone(), sound, 48_000, 0);
        // The same clip again while held does not start.
        player.start(clip.clone(), sound, 48_000, 0);
        assert_eq!(player.playing.len(), 1);
        assert_eq!(player.slots[&7][SLOTS - 1].map(|(_, c)| c), Some(500_036));
        let voices = |restarted, gain, stopped| Kh2Voices {
            owner: 7,
            restarted,
            gain,
            stopped,
        };
        // It follows its owner, and falls silent while the owner is stopped.
        player.follow(&voices(false, [0.0, 0.75], false));
        assert_eq!(player.playing[0].gain, [0.0, 0.75]);
        player.follow(&voices(false, [1.0; 2], true));
        assert!(player.playing[0].muted);
        assert_eq!(player.playing[0].gain, [0.0, 0.75]);
        player.follow(&voices(false, [1.0; 2], false));
        assert!(!player.playing[0].muted);
        // A new motion fades it out over ten driver ticks and frees the slot,
        // so the clip may start again.
        player.stop_owner(7);
        assert!(player.slots[&7].iter().all(Option::is_none));
        player.start(clip.clone(), sound, 48_000, 1);
        assert_eq!(player.playing.len(), 2);
        let mut out = vec![0i16; 2 * 1999];
        player.render(None, 48_000, &mut [&mut out[..]]);
        assert_eq!(player.playing.len(), 2, "the tenth tick has not come");
        let mut out = vec![0i16; 2];
        player.render(None, 48_000, &mut [&mut out[..]]);
        assert_eq!(player.playing.len(), 1, "the faded clip is gone");
        // A clip that ended frees its slot on the next follow.
        player.playing.clear();
        player.follow(&voices(false, [1.0; 2], false));
        assert!(player.slots[&7].iter().all(Option::is_none));
    }

    #[test]
    fn a_fade_steps_a_tenth_a_tick_heard_a_tick_late_and_keys_off_on_the_tenth() {
        assert_eq!(fade_level(0), 1.0);
        assert_eq!(fade_level(1), 1.0);
        assert_eq!(fade_level(2), (0x3fff - 1638) as f32 / 0x3fff as f32);
        assert_eq!(fade_level(9), (0x3fff - 8 * 1638) as f32 / 0x3fff as f32);
        assert_eq!(fade_level(10), 0.0);
    }

    #[test]
    fn a_clip_can_share_an_earlier_clips_samples() {
        let mut b = bank_bytes();
        b[8..12].copy_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(&501_035u32.to_le_bytes());
        b.extend_from_slice(&[1, 1, 0, 0]);
        b.extend_from_slice(&24_000u32.to_le_bytes());
        b.extend_from_slice(&0.25f32.to_bits().to_le_bytes());
        b.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        b.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&500_035u32.to_le_bytes());
        let bank = Bank::parse(&b).unwrap();
        assert_eq!(bank.len(), 2);
        let (first, second) = (&bank.clips[&500_035], &bank.clips[&501_035]);
        assert!(Arc::ptr_eq(&first.samples, &second.samples));
        assert!(first.decoded() && second.decoded());
        assert_eq!(second.volume, 0.25);
        let mut bad = b.clone();
        let at = bad.len() - 4;
        bad[at..].copy_from_slice(&7u32.to_le_bytes());
        assert!(Bank::parse(&bad).is_err());
    }

    /// One MS ADPCM clip (a one-block mono stream) with `flags`.
    fn adpcm_bank(flags: u8) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&501_035u32.to_le_bytes());
        b.extend_from_slice(&[1, flags, 0, 0]);
        for word in [
            24_000u32,
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            6,
        ] {
            b.extend_from_slice(&word.to_le_bytes());
        }
        for word in [9u16, 6, 1] {
            b.extend_from_slice(&word.to_le_bytes());
        }
        b.extend_from_slice(&256i16.to_le_bytes());
        b.extend_from_slice(&0i16.to_le_bytes());
        let body = [0u8, 16, 0, 100, 0, 50, 0, 0x11, 0xf0];
        b.extend_from_slice(&(body.len() as u32).to_le_bytes());
        b.extend_from_slice(&body);
        b
    }

    #[test]
    fn adpcm_clips_decode_on_reading_or_when_first_played() {
        let read = Bank::parse(&adpcm_bank(ADPCM)).unwrap();
        assert!(read.clip(501_035).unwrap().decoded());
        let bank = Bank::parse(&adpcm_bank(ADPCM | ON_USE)).unwrap();
        let clip = bank.clip(501_035).unwrap();
        assert!(!clip.decoded());
        assert_eq!(&clip.samples()[..], [50, 100, 116, 132, 116, 116]);
        assert!(clip.decoded());
        assert_eq!(clip.frames(), 6);
        // A frame count the blocks do not hold, or an unknown flag, refuses.
        let mut bad = adpcm_bank(ADPCM);
        bad[36..40].copy_from_slice(&7u32.to_le_bytes());
        assert!(Bank::parse(&bad).is_err());
        assert!(Bank::parse(&adpcm_bank(ADPCM | 8)).is_err());
    }

    #[test]
    fn deflated_adpcm_clips_decode_the_same() {
        use std::io::Write;
        let plain = adpcm_bank(ADPCM | ON_USE);
        let body = &plain[plain.len() - 9..];
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(body).unwrap();
        let stored = encoder.finish().unwrap();
        let mut b = plain[..plain.len() - 9].to_vec();
        b[17] = ADPCM | ON_USE | DEFLATED;
        b.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        b.extend_from_slice(&stored);
        let bank = Bank::parse(&b).unwrap();
        assert_eq!(
            &bank.clip(501_035).unwrap().samples()[..],
            [50, 100, 116, 132, 116, 116]
        );
    }
}
