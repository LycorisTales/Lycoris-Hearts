//! The world-sound share of the game's sound, handed to an HD-haptics output.
//!
//! The playback worker writes each submitted block at the timeline sample it
//! starts on, and keeps the playhead (the sample now leaving the speakers)
//! current. A haptics stream reads the share back at that playhead, so the
//! pad moves with the sound rather than when the block was rendered. One tap
//! serves the process; a service stamps its writes with its own owner number,
//! and the reader follows whichever service last moved its playhead.
use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

/// About 0.68 s at 48 kHz: more than the device queue ever leads playback.
const CAPACITY: usize = 1 << 15;
/// A reader further than this from the playhead jumps to it.
const RESYNC_SECONDS: f64 = 0.02;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stream {
    owner: u64,
    generation: u64,
}

#[derive(Debug, Clone, Copy)]
struct Playhead {
    stream: Stream,
    sample: u64,
    at: Instant,
    playing: bool,
    rate: u32,
}

struct State {
    frames: Box<[[i16; 2]]>,
    /// The timeline sample each slot holds, plus one; zero is empty.
    tags: Box<[u64]>,
    stream: Option<Stream>,
    playhead: Option<Playhead>,
    /// The timeline position the reader outputs next.
    read: Option<f64>,
}

pub struct HapticTap {
    state: Mutex<State>,
    owners: AtomicU64,
}

impl HapticTap {
    fn new() -> Self {
        Self {
            state: Mutex::new(State {
                frames: vec![[0; 2]; CAPACITY].into(),
                tags: vec![0; CAPACITY].into(),
                stream: None,
                playhead: None,
                read: None,
            }),
            owners: AtomicU64::new(0),
        }
    }

    /// The process's tap.
    pub fn shared() -> &'static Self {
        static TAP: OnceLock<HapticTap> = OnceLock::new();
        TAP.get_or_init(Self::new)
    }

    /// A number for one playback service's writes.
    pub(crate) fn owner(&self) -> u64 {
        self.owners.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Store interleaved stereo `share` starting at timeline sample `start`.
    pub(crate) fn write(&self, owner: u64, generation: u64, start: u64, share: &[i16]) {
        let stream = Stream { owner, generation };
        let mut state = self.lock();
        if state.stream != Some(stream) {
            state.tags.fill(0);
            state.stream = Some(stream);
        }
        for (offset, frame) in share.chunks_exact(2).enumerate() {
            let sample = start + offset as u64;
            let slot = sample as usize & (CAPACITY - 1);
            state.frames[slot] = [frame[0], frame[1]];
            state.tags[slot] = sample + 1;
        }
    }

    /// The timeline sample leaving the speakers now.
    pub(crate) fn playhead(
        &self,
        owner: u64,
        generation: u64,
        sample: u64,
        playing: bool,
        rate: u32,
    ) {
        let stream = Stream { owner, generation };
        let mut state = self.lock();
        if state.playhead.is_some_and(|head| head.stream != stream) {
            state.read = None;
        }
        state.playhead = Some(Playhead {
            stream,
            sample,
            at: Instant::now(),
            playing,
            rate: rate.max(1),
        });
    }

    /// Fill `out` with the share as it plays, at `rate` frames per second,
    /// each channel in -1.0..=1.0, for frames that reach the actuators `lead`
    /// frames from now. Silence while nothing plays.
    pub fn read(&self, out: &mut [[f32; 2]], rate: u32, lead: u32) {
        out.fill([0.0; 2]);
        let mut state = self.lock();
        let Some(head) = state.playhead.filter(|head| head.playing) else {
            state.read = None;
            return;
        };
        let step = f64::from(head.rate) / f64::from(rate.max(1));
        let now = head.sample as f64
            + head.at.elapsed().as_secs_f64() * f64::from(head.rate)
            + f64::from(lead) * step;
        let limit = RESYNC_SECONDS * f64::from(head.rate);
        let mut read = match state.read {
            Some(read) if (read - now).abs() <= limit => read,
            _ => now,
        };
        if state.stream == Some(head.stream) {
            for frame in out.iter_mut() {
                let sample = read as u64;
                let slot = sample as usize & (CAPACITY - 1);
                if state.tags[slot] == sample + 1 {
                    let [left, right] = state.frames[slot];
                    *frame = [f32::from(left) / 32768.0, f32::from(right) / 32768.0];
                }
                read += step;
            }
        } else {
            read += step * out.len() as f64;
        }
        state.read = Some(read);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_share_at_the_playhead_and_nothing_once_stopped() {
        let tap = HapticTap::new();
        let owner = tap.owner();
        let share: Vec<i16> = (0..800).flat_map(|i| [i as i16, -(i as i16)]).collect();
        tap.write(owner, 1, 1000, &share);
        tap.playhead(owner, 1, 1200, true, 48_000);
        let mut out = [[0.0; 2]; 4];
        tap.read(&mut out, 48_000, 0);
        // Read from the playhead (allowing for the instant since it was set).
        let first = out[0][0] * 32768.0;
        assert!((200.0..260.0).contains(&first), "{first}");
        assert_eq!(out[1][0] * 32768.0, first + 1.0);
        assert_eq!(out[1][1], -out[1][0]);

        tap.playhead(owner, 1, 1300, false, 48_000);
        tap.read(&mut out, 48_000, 0);
        assert!(out.iter().all(|frame| *frame == [0.0; 2]));

        // Another generation's writes clear the older ones.
        tap.write(owner, 2, 5000, &share[..2]);
        tap.playhead(owner, 2, 1200, true, 48_000);
        tap.read(&mut out, 48_000, 0);
        assert!(out.iter().all(|frame| *frame == [0.0; 2]));
    }
}
