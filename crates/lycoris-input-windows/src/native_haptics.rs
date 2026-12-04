//! DualSense HD haptics output: an exclusive-mode WASAPI stream on the pad's
//! four-channel USB audio endpoint. Exclusive mode bypasses the shared mixer,
//! so neither the endpoint volume (0% out of the box) nor the speaker layout
//! can attenuate or fold channels 3/4. All COM objects live on one thread.
use crate::{
    InputError,
    haptics::{HAPTIC_CHANNELS, HapticControl, HapticSynth, HapticTarget, SoundSource},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    thread::JoinHandle,
};
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Media::Audio::{
            AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK, DEVICE_STATE_ACTIVE, IAudioClient,
            IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
            WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eRender,
        },
        Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE},
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
            STGM_READ, StructuredStorage::PropVariantToString,
        },
        System::Threading::{CreateEventW, WaitForSingleObject},
    },
    core::Result as WinResult,
};

const RATE: u32 = 48_000;
/// FL | FR | BL | BR: the haptic actuators are the back pair.
const QUAD_MASK: u32 = 0x33;

/// One open stream. Dropping it stops the thread, which stops the actuators.
pub struct HapticOutput {
    control: HapticControl,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub name: String,
}

impl HapticOutput {
    /// Open the single DualSense haptic endpoint. Several pads are refused,
    /// because no audio endpoint names its HID twin.
    /// `sound` fills each period with the game's world-sound share as it plays.
    pub fn open(sound: SoundSource) -> Result<Self, InputError> {
        let control = HapticControl::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, opened) = sync_channel(1);
        let thread_control = control.clone();
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("dualsense-haptics".into())
            .spawn(move || run(&thread_control, &thread_stop, &ready, sound))
            .map_err(|e| InputError(format!("haptics thread: {e}")))?;
        match opened.recv() {
            Ok(Ok(name)) => Ok(Self {
                control,
                stop,
                thread: Some(thread),
                name,
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err(InputError("haptics thread ended before opening".into()))
            }
        }
    }

    pub fn set(&self, target: HapticTarget) {
        self.control.set(target);
    }
}

impl Drop for HapticOutput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn error(context: &str, e: windows::core::Error) -> InputError {
    InputError(format!("{context}: {e}"))
}

fn run(
    control: &HapticControl,
    stop: &AtomicBool,
    ready: &SyncSender<Result<String, InputError>>,
    sound: SoundSource,
) {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    match Stream::open() {
        Ok(stream) => {
            let _ = ready.send(Ok(stream.name.clone()));
            stream.pump(control, stop, sound);
        }
        Err(e) => {
            let _ = ready.send(Err(e));
        }
    }
    if initialized {
        unsafe { CoUninitialize() };
    }
}

struct Stream {
    name: String,
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    frames: u32,
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
        let _ = unsafe { CloseHandle(self.event) };
    }
}

fn quad_pcm16() -> WAVEFORMATEXTENSIBLE {
    let block = (HAPTIC_CHANNELS * 2) as u16;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: HAPTIC_CHANNELS as u16,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: 16,
            cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
                - std::mem::size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 16,
        },
        dwChannelMask: QUAD_MASK,
        SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
    }
}

fn friendly_name(device: &IMMDevice) -> WinResult<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        let value = store.GetValue(&PKEY_Device_FriendlyName)?;
        let mut buffer = [0u16; 256];
        PropVariantToString(&value, &mut buffer)?;
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        Ok(String::from_utf16_lossy(&buffer[..len]))
    }
}

/// Windows names it "Speakers (DualSense Wireless Controller)"; older drivers
/// say "Wireless Controller", which a DualShock 4 shares, so the exclusive
/// quad-format check below is what admits an endpoint.
fn names_dualsense(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("dualsense") || lower.contains("wireless controller")
}

impl Stream {
    fn open() -> Result<Self, InputError> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| error("audio device enumerator", e))?;
        let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
            .map_err(|e| error("audio endpoints", e))?;
        let count = unsafe { devices.GetCount() }.map_err(|e| error("audio endpoints", e))?;
        let format = quad_pcm16();
        let mut found = Vec::new();
        for index in 0..count {
            let Ok(device) = (unsafe { devices.Item(index) }) else {
                continue;
            };
            let Ok(name) = friendly_name(&device) else {
                continue;
            };
            if !names_dualsense(&name) {
                continue;
            }
            let Ok(client) = (unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }) else {
                continue;
            };
            let supported = unsafe {
                client.IsFormatSupported(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    (&raw const format).cast::<WAVEFORMATEX>(),
                    None,
                )
            };
            if supported.is_ok() {
                found.push((device, name));
            }
        }
        let (device, name) = match found.len() {
            1 => found
                .pop()
                .ok_or_else(|| InputError("haptic endpoint selection lost its match".into()))?,
            0 => {
                return Err(InputError(
                    "no DualSense haptic endpoint accepts exclusive 4-channel audio (USB required; Windows Sound → device Properties → Advanced → allow exclusive control)".into(),
                ));
            }
            n => {
                return Err(InputError(format!(
                    "{n} DualSense haptic endpoints are connected; haptics need exactly one"
                )));
            }
        };
        Self::initialize(&device, name, &format)
    }

    fn initialize(
        device: &IMMDevice,
        name: String,
        format: &WAVEFORMATEXTENSIBLE,
    ) -> Result<Self, InputError> {
        let pointer = (&raw const *format).cast::<WAVEFORMATEX>();
        let activate = || {
            unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }
                .map_err(|e| error("haptic audio client", e))
        };
        let mut client = activate()?;
        let mut period = 0i64;
        unsafe { client.GetDevicePeriod(Some(&mut period), None) }
            .map_err(|e| error("haptic device period", e))?;
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
        let mut result = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                flags,
                period,
                period,
                pointer,
                None,
            )
        };
        if let Err(e) = &result
            && e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED
        {
            // Exclusive event mode needs a period that is a whole number of
            // frames: retry with the aligned size the failed call reported.
            let frames = unsafe { client.GetBufferSize() }
                .map_err(|e| error("haptic buffer alignment", e))?;
            period = (10_000_000.0 * f64::from(frames) / f64::from(RATE)).round() as i64;
            client = activate()?;
            result = unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    flags,
                    period,
                    period,
                    pointer,
                    None,
                )
            };
        }
        result.map_err(|e| error("exclusive haptic stream", e))?;
        let event = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|e| error("haptic event", e))?;
        let frames = match unsafe { client.SetEventHandle(event) }
            .and_then(|()| unsafe { client.GetBufferSize() })
        {
            Ok(frames) => frames,
            Err(e) => {
                let _ = unsafe { CloseHandle(event) };
                return Err(error("haptic buffer", e));
            }
        };
        let render = match unsafe { client.GetService::<IAudioRenderClient>() } {
            Ok(render) => render,
            Err(e) => {
                let _ = unsafe { CloseHandle(event) };
                return Err(error("haptic render client", e));
            }
        };
        Ok(Self {
            name,
            client,
            render,
            event,
            frames,
        })
    }

    fn fill(
        &self,
        synth: &mut HapticSynth,
        target: HapticTarget,
        sound: &[[f32; 2]],
        scratch: &mut Vec<f32>,
    ) -> bool {
        let frames = self.frames as usize;
        scratch.resize(frames * HAPTIC_CHANNELS, 0.0);
        synth.render(target, sound, HAPTIC_CHANNELS, scratch);
        let Ok(data) = (unsafe { self.render.GetBuffer(self.frames) }) else {
            return false;
        };
        // SAFETY: an exclusive buffer of `frames` 16-bit quad frames, owned
        // until ReleaseBuffer below.
        let samples =
            unsafe { std::slice::from_raw_parts_mut(data.cast::<i16>(), frames * HAPTIC_CHANNELS) };
        for (out, value) in samples.iter_mut().zip(scratch.iter()) {
            *out = (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        }
        unsafe { self.render.ReleaseBuffer(self.frames, 0) }.is_ok()
    }

    fn pump(self, control: &HapticControl, stop: &AtomicBool, mut sound: SoundSource) {
        let mut synth = HapticSynth::new(RATE);
        let mut scratch = Vec::new();
        let mut felt = vec![[0.0; 2]; self.frames as usize];
        if !self.fill(&mut synth, HapticTarget::default(), &[], &mut scratch)
            || unsafe { self.client.Start() }.is_err()
        {
            return;
        }
        while !stop.load(Ordering::Acquire) {
            if unsafe { WaitForSingleObject(self.event, 200) } != WAIT_OBJECT_0 {
                continue;
            }
            // This buffer plays once the one queued before it has.
            sound(&mut felt, RATE, self.frames);
            if !self.fill(&mut synth, control.get(), &felt, &mut scratch) {
                // The pad was unplugged or another app took the endpoint.
                return;
            }
        }
        // One silent buffer so the actuators stop on the last period.
        let _ = self.fill(&mut synth, HapticTarget::default(), &[], &mut scratch);
    }
}
