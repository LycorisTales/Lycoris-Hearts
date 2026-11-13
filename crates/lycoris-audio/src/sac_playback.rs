//! Reusable SAC worker/device lifecycle. Portable arithmetic is not bit-exact
//! with the hardware.
use crate::{
    device::{DeviceMetadata, DeviceStats, OutputDevice},
    sac_decoder::Decoder,
    transport::{self, Generation},
};
use lycoris_formats::sac::{EncodedStream, arithmetic::Portable, decoder};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const SAMPLE_RATE: u32 = 48_000;
const MAX_SEEK_REPLAY_FRAMES: u64 = SAMPLE_RATE as u64 * 60 * 60;

#[derive(Clone)]
pub struct PreparedSac {
    input: Arc<[u8]>,
    tables: Arc<decoder::Tables>,
}

impl PreparedSac {
    pub fn new(input: Arc<[u8]>, tables: Arc<decoder::Tables>) -> io::Result<Self> {
        if input.len() > 128 * 1024 * 1024 {
            return Err(io::Error::other(
                "prepared SAC exceeds 128 MiB input budget",
            ));
        }
        let stream = EncodedStream::parse(&input)?;
        stream.final_frame_samples()?;
        stream.loop_entry()?;
        Ok(Self { input, tables })
    }

    pub fn input(&self) -> &Arc<[u8]> {
        &self.input
    }
    pub fn tables(&self) -> &Arc<decoder::Tables> {
        &self.tables
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PlaybackOptions {
    pub gain: i16,
    pub looping: bool,
    pub start_sample: u64,
    pub muted: bool,
}

#[derive(Default)]
struct Progress {
    cancelled: AtomicBool,
    done: AtomicBool,
    produced: AtomicU64,
}

struct Worker {
    progress: Arc<Progress>,
    handle: Option<JoinHandle<io::Result<()>>>,
    failure: Option<(io::ErrorKind, String)>,
}

impl Worker {
    fn join(&mut self) -> io::Result<()> {
        if let Some((kind, message)) = &self.failure {
            return Err(io::Error::new(*kind, message.clone()));
        }
        if let Some(handle) = self.handle.take() {
            let result = handle
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("SAC playback worker panicked")));
            if let Err(error) = result {
                self.failure = Some((error.kind(), error.to_string()));
                return Err(error);
            }
        }
        Ok(())
    }
    fn finished(&self) -> bool {
        self.progress.done.load(Ordering::Acquire)
            || self.failure.is_some()
            || self.handle.as_ref().is_some_and(JoinHandle::is_finished)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.progress.cancelled.store(true, Ordering::Release);
        let _ = self.join();
    }
}

pub struct Playback {
    device: Option<OutputDevice>,
    metadata: DeviceMetadata,
    stats: Arc<DeviceStats>,
    worker: Worker,
    control: transport::Control,
    generation: Generation,
}

impl Playback {
    pub fn start(prepared: PreparedSac, options: PlaybackOptions) -> io::Result<Self> {
        if options.start_sample > MAX_SEEK_REPLAY_FRAMES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "initial SAC seek exceeds one-hour replay budget",
            ));
        }
        let started = Instant::now();
        let (producer, consumer, control) = transport::channel(8192).map_err(transport_error)?;
        let generation = control.generation();
        let progress = Arc::new(Progress::default());
        let thread_progress = Arc::clone(&progress);
        let handle = thread::Builder::new()
            .name("sac-playback".to_owned())
            .spawn(move || {
                let result = produce(prepared, options, producer, generation, &thread_progress);
                thread_progress.done.store(true, Ordering::Release);
                result
            })?;
        let mut worker = Worker {
            progress,
            handle: Some(handle),
            failure: None,
        };
        loop {
            if started.elapsed() >= Duration::from_secs(5) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "SAC startup preparation exceeded five seconds",
                ));
            }
            if worker.finished() {
                worker.join()?;
                break;
            }
            if worker.progress.produced.load(Ordering::Acquire) >= 4096 {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let device = OutputDevice::open_default(SAMPLE_RATE, consumer)?;
        let metadata = DeviceMetadata {
            name: device.metadata.name.clone(),
            sample_rate: device.metadata.sample_rate,
            channels: device.metadata.channels,
            sample_format: device.metadata.sample_format,
        };
        let stats = Arc::clone(&device.stats);
        device.start()?;
        Ok(Self {
            device: Some(device),
            metadata,
            stats,
            worker,
            control,
            generation,
        })
    }

    pub fn metadata(&self) -> &DeviceMetadata {
        &self.metadata
    }
    pub fn stats(&self) -> Arc<DeviceStats> {
        Arc::clone(&self.stats)
    }
    pub fn generation(&self) -> Generation {
        self.generation
    }
    /// Frames queued since start_sample; excludes samples replayed during seek.
    pub fn produced_frames(&self) -> u64 {
        self.worker.progress.produced.load(Ordering::Acquire)
    }

    pub fn pause(&self) -> io::Result<()> {
        self.device()?.pause()
    }
    pub fn resume(&self) -> io::Result<()> {
        self.device()?.start()
    }
    fn device(&self) -> io::Result<&OutputDevice> {
        self.device
            .as_ref()
            .ok_or_else(|| io::Error::other("SAC playback is stopped"))
    }

    /// Wait for matching EOF and its predicted device drain. Keep the stream
    /// running. Timeout leaves playback active; stop/drop cancels a looping stream.
    /// No physical speaker-latency or bit-exact accuracy claim is made.
    pub fn wait_finished(&mut self, timeout: Duration) -> io::Result<()> {
        self.device()?;
        let started = Instant::now();
        loop {
            if self.worker.finished() {
                self.worker.join()?;
            }
            if self.stats.errors.load(Ordering::Relaxed) != 0 {
                return Err(io::Error::other("SAC output device reported an error"));
            }
            if self.stats.completion_generation.load(Ordering::Acquire) == self.generation.value() {
                let remaining = timeout.saturating_sub(started.elapsed());
                self.device()?.wait_for_drain(self.generation, remaining)?;
                return self.worker.join();
            }
            if started.elapsed() >= timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "SAC playback completion timed out",
                ));
            }
            thread::sleep((timeout - started.elapsed().min(timeout)).min(Duration::from_millis(1)));
        }
    }

    /// Idempotently invalidate queued audio, stop the device and join the worker.
    /// A requested cancellation is successful; unrelated worker errors propagate.
    pub fn stop(&mut self) -> io::Result<()> {
        self.worker
            .progress
            .cancelled
            .store(true, Ordering::Release);
        let mut device_result = Ok(());
        if let Some(device) = self.device.take() {
            let invalidation = self.control.invalidate().map_err(transport_error);
            let paused = device.pause();
            drop(device);
            device_result = invalidation.map(|_| ()).and(paused);
        }
        let worker_result = match self.worker.join() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
            result => result,
        };
        device_result.and(worker_result)
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn transport_error(error: transport::Error) -> io::Error {
    io::Error::other(format!("SAC transport: {error:?}"))
}

fn check_cancel(progress: &Progress) -> io::Result<()> {
    if progress.cancelled.load(Ordering::Acquire) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "SAC playback cancelled",
        ))
    } else {
        Ok(())
    }
}

fn enqueue(
    progress: &Progress,
    mut operation: impl FnMut() -> Result<(), transport::Error>,
) -> io::Result<()> {
    loop {
        check_cancel(progress)?;
        match operation() {
            Ok(()) => return Ok(()),
            Err(transport::Error::Full { .. }) => thread::sleep(Duration::from_millis(1)),
            Err(error) => return Err(transport_error(error)),
        }
    }
}

fn produce(
    prepared: PreparedSac,
    options: PlaybackOptions,
    mut producer: transport::Producer,
    generation: Generation,
    progress: &Progress,
) -> io::Result<()> {
    check_cancel(progress)?;
    let parameters = decoder::FrameParameters {
        gain: options.gain,
        pass1_entry_vf1: [[0; 4]; 2],
        pass3_entry_vf2: [[0; 4]; 2],
    };
    let mut decoder = Decoder::new(
        &prepared.input,
        &prepared.tables,
        parameters,
        decoder::State::default(),
        Portable::default(),
        options.looping,
    )?;
    decoder.seek(options.start_sample, MAX_SEEK_REPLAY_FRAMES, |_, _| {
        !progress.cancelled.load(Ordering::Acquire)
    })?;
    let mut pcm = [[0; 2]; 1024];
    loop {
        check_cancel(progress)?;
        let count = decoder.read_frames(&mut pcm)?;
        if count == 0 {
            return enqueue(progress, || producer.finish(generation));
        }
        if options.muted {
            pcm[..count].fill([0; 2]);
        }
        enqueue(progress, || producer.try_push(generation, &pcm[..count]))?;
        progress.produced.fetch_add(count as u64, Ordering::Release);
    }
}

#[cfg(test)]
#[path = "../tests/unit/sac_playback/tests.rs"]
mod tests;
