//! The initial-settings sound owner, driven by the host's 60 Hz menu Run.
//!
//! Initial settings own BGM 0x26 only during New Game. Camp Settings retains
//! the caller's music and opening SE
//! decoder through its own fade and the paused-world audio hold.

use crate::{
    audio_lane::{AudioLane, AudioOptions, SettingsMusicHold},
    media_output::MediaOutputClient,
};
use lycoris_engine::world::audio::{
    AudioPublication, AudioRequestKind, AudioRequestRecord, SeParams, SpatialVolume,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError},
};

/// Flau's file vocals (character 5): SE bank -2 is kind 1 and bank -3
/// is kind 2, each alias `id * 10000 + 5` holding one short line. Speaker
/// Settings plays one of them from where Flau stands.
const FLAU_VOICES: [(i32, u32); 14] = [
    (-2, 10005),
    (-2, 20005),
    (-2, 30005),
    (-2, 40005),
    (-3, 10005),
    (-3, 20005),
    (-3, 30005),
    (-3, 40005),
    (-3, 60005),
    (-3, 70005),
    (-3, 300005),
    (-3, 310005),
    (-3, 320005),
    (-3, 330005),
];

/// Camp menu sounds, from the resident KEEPSE bank zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSound {
    Cursor,
    Confirm,
    Cancel,
    Warning,
    /// The field's camp-menu opening cue (Triangle/R1, field_control_runtime).
    MenuOpen,
}

impl MenuSound {
    pub const fn id(self) -> u32 {
        match self {
            Self::Cursor => 0,
            Self::Confirm => 1,
            Self::Cancel => 2,
            Self::Warning => 3,
            Self::MenuOpen => 5,
        }
    }
}

const INITIAL_SETTINGS_BGM: u32 = 0x26;
const INITIAL_SETTINGS_VOLUME: i32 = 0x61A8;
const NEW_GAME_STOP_TICKS: u8 = 45;
const CAMP_CLOSE_TICKS: u8 = 15;
const EFFECT_DRAIN_LIMIT_TICKS: u16 = 300;

pub struct SettingsAudio {
    lane: AudioLane,
    prepared_title_music: Option<lycoris_engine::bgm_source::BgmPreparedAdmission>,
    caller_music: Option<SettingsMusicHold>,
    tick: u64,
    new_game: bool,
    opening_pending: bool,
    stop_pending: bool,
    close_ticks: Option<u8>,
    last_sound_tick: Option<u64>,
    effects_completion: Option<Receiver<()>>,
    effects_wait_ticks: u16,
    closed: bool,
    sounds: Vec<MenuSound>,
    /// Speaker Settings: Flau's lines to start, each with its 3D volume.
    voices: Vec<(i32, u32, SpatialVolume)>,
    /// The game source, for the banks a kept game sound service must bind.
    source: PathBuf,
    assets: Option<lycoris_session_assets::SourceAssets>,
    voice_seed: u64,
    last_voice: Option<usize>,
}

impl SettingsAudio {
    /// The title selection already published its cue. Keep that same
    /// decoder, queued PCM and publication stream through initial Settings.
    pub fn from_title_audio(mut lane: AudioLane, source: &Path) -> io::Result<Self> {
        lane.continue_from_next_tick()?;
        lane.set_title_sound_paused(false)?;
        let prepared_title_music = if lane.retained_title_sound().is_some() {
            use lycoris_engine::world::EventAssets;
            // Initial Settings selects a new SAC; the
            // kept title sound service still drives the source clock and KEEP0.
            // Prepare immutable bytes only, without creating a service.
            let (mut assets, _, _) = lycoris_session_assets::SourceAssets::open(source)?;
            Some(
                assets
                    .prepare_bgm_source(INITIAL_SETTINGS_BGM)?
                    .ok_or_else(|| io::Error::other("Settings music not prepared"))?,
            )
        } else {
            None
        };
        eprintln!(
            "settings.audio stage=title-handoff retained=true replayed_confirm=0 {}",
            lane.counters().summary()
        );
        let mut audio = Self::with_lane(lane, true, source);
        audio.prepared_title_music = prepared_title_music;
        // This start tick also covers the already-published selection cue if Back
        // is accepted before Settings has published another menu sound.
        audio.last_sound_tick = Some(0);
        Ok(audio)
    }

    pub(crate) fn retain_caller_music(&mut self, hold: Option<SettingsMusicHold>) {
        // This is the caller's existing decoder, including Camp's confirm
        // sound already playing before the Settings child opened.
        self.caller_music = hold;
    }

    fn with_lane(lane: AudioLane, new_game: bool, source: &Path) -> Self {
        Self {
            lane,
            prepared_title_music: None,
            caller_music: None,
            tick: 0,
            new_game,
            opening_pending: true,
            stop_pending: false,
            close_ticks: None,
            last_sound_tick: None,
            effects_completion: None,
            effects_wait_ticks: 0,
            closed: false,
            sounds: Vec::new(),
            voices: Vec::new(),
            source: source.to_path_buf(),
            assets: None,
            voice_seed: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0x9E37_79B9, |since| since.as_nanos() as u64)
                | 1,
            last_voice: None,
        }
    }
    pub fn open(
        source: &Path,
        options: &AudioOptions,
        media: MediaOutputClient,
        new_game: bool,
    ) -> Self {
        // Settings has one music/effects source and never needs the
        // recording tracks.
        let mut menu_options = options.clone();
        menu_options.recording = None;
        menu_options.track_devices = Default::default();
        let lane = if new_game {
            AudioLane::attach_to_output(&menu_options, 0, media)
        } else {
            // This leaves the caller's event/movie token and buffered media
            // intact. Attaching another ordinary event lane would replace it.
            AudioLane::attach_menu_to_output(&menu_options, 0, media)
        };
        let mut audio = Self::with_lane(lane, new_game, source);
        if let Err(error) = audio.start_menu_sound() {
            eprintln!("settings.audio stage=menu-sound error={error}");
        }
        audio
    }

    /// Run this menu's own lane on the game sound service, as the title's
    /// lane does. A source without one keeps the lane as it is.
    fn start_menu_sound(&mut self) -> io::Result<()> {
        use lycoris_engine::world::EventAssets;
        let (mut assets, _, _) = lycoris_session_assets::SourceAssets::open(&self.source)?;
        let music = if self.new_game {
            assets.prepare_bgm_source(INITIAL_SETTINGS_BGM)?
        } else {
            None
        };
        if self.new_game && music.is_none() {
            return Ok(());
        }
        if self.lane.start_menu_sound(&mut assets)? {
            self.prepared_title_music = music;
            self.assets = Some(assets);
        }
        Ok(())
    }

    pub fn queue(&mut self, sound: MenuSound) {
        if !self.closed {
            self.sounds.push(sound);
        }
    }

    /// One of Flau's lines, never the same one twice running, at `volume`.
    pub fn queue_voice(&mut self, volume: SpatialVolume) {
        if self.closed {
            return;
        }
        // xorshift64: a menu toy, not a simulation input.
        let mut pick = || {
            self.voice_seed ^= self.voice_seed << 13;
            self.voice_seed ^= self.voice_seed >> 7;
            self.voice_seed ^= self.voice_seed << 17;
            (self.voice_seed % FLAU_VOICES.len() as u64) as usize
        };
        let mut index = pick();
        if Some(index) == self.last_voice {
            index = (index + 1 + pick() % (FLAU_VOICES.len() - 1)) % FLAU_VOICES.len();
        }
        self.last_voice = Some(index);
        let (bank, alias) = FLAU_VOICES[index];
        self.voices.push((bank, alias, volume));
    }

    /// Publish exactly once per host menu tick, including the closing fade.
    pub fn tick(&mut self) -> io::Result<()> {
        if self.closed {
            return Ok(());
        }
        // Loading waits for the music transition to go idle before replacing
        // title music. Ordinary Sound Runs still finish the pending stop.
        let opening_ready = !self.opening_pending
            || self.close_ticks.is_some()
            || self.retained_music_transition_idle()?;
        let opening = self.opening_pending && opening_ready;
        if opening {
            self.opening_pending = false;
        }
        let start_bgm = self.new_game && opening && self.close_ticks.is_none();
        let stopping = std::mem::take(&mut self.stop_pending);
        let mut publication = menu_audio_publication(
            self.tick,
            start_bgm,
            // The exit stops only after Settings selected its music.
            // Prepared music still waiting for Idle is not Settings' to stop yet.
            self.new_game && stopping && self.prepared_title_music.is_none(),
            std::mem::take(&mut self.sounds),
        );
        for (bank, id, volume) in std::mem::take(&mut self.voices) {
            publication.requests.push(AudioRequestRecord {
                tick: self.tick,
                generation: 0,
                order: publication.requests.len(),
                kind: AudioRequestKind::SePlay {
                    bank,
                    id,
                    packed: 0,
                    positional: true,
                    in_world: false,
                    spatial: Some(volume),
                    params: SeParams {
                        p5: 0,
                        p6: 0x70,
                        p7: 0x40,
                        p8: 0,
                    },
                },
            });
        }
        if publication
            .requests
            .iter()
            .any(|record| matches!(record.kind, AudioRequestKind::SePlay { .. }))
        {
            self.last_sound_tick = Some(self.tick);
            self.effects_completion = None;
        }
        if opening {
            let confirm_requests = publication
                .requests
                .iter()
                .filter(|record| {
                    matches!(record.kind, AudioRequestKind::SePlay { bank: 0, id: 1, .. })
                })
                .count();
            eprintln!(
                "settings.audio stage=menu-opening new_game={} tick={} confirm_requests={confirm_requests}",
                self.new_game, self.tick,
            );
        }
        if let Some(owner) = self.lane.retained_title_sound() {
            let sound_banks = match self.voice_bank_admissions(&owner) {
                Ok(banks) => banks,
                Err(error) => {
                    eprintln!("settings.audio stage=flau-voice error={error}");
                    Vec::new()
                }
            };
            let prepared = start_bgm
                .then(|| self.prepared_title_music.take())
                .flatten()
                .into_iter()
                .collect();
            // Bind the new immutable SAC and any file vocals at the existing
            // service's next Run boundary; requests are committed only once.
            owner.publish(&publication, prepared, sound_banks, None)?;
        } else if start_bgm && self.prepared_title_music.is_some() {
            return Err(io::Error::other("Settings music has no sound service"));
        } else {
            self.lane.publish_title_sound(&publication)?;
        }
        self.tick = self
            .tick
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Settings sound frame counter overflow"))?;
        if let Some(remaining) = &mut self.close_ticks {
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 {
                self.finish_effects_before_eof()?;
            }
        }
        Ok(())
    }

    /// The file vocals a kept game sound service is waiting for, to bind
    /// with its next Run (the session does the same before each Run). A vocal
    /// the source lacks is answered as absent, so its Play retires silently.
    fn voice_bank_admissions(
        &mut self,
        owner: &crate::bgm_bridge::RetainedTitleSound,
    ) -> io::Result<Vec<lycoris_engine::native_sound::NativeSoundBankAdmission>> {
        use lycoris_engine::native_sound::NativeSoundBankAdmission;
        use lycoris_engine::world::EventAssets;
        let mut wanted = std::collections::BTreeSet::new();
        for request in owner.port()?.sound_demands()? {
            match request.bank {
                -2 => wanted.insert((-2, 1, request.id)),
                -3 => wanted.insert((-3, 2, request.id)),
                _ => continue,
            };
        }
        let mut banks = Vec::with_capacity(wanted.len());
        for (bank, kind, id) in wanted {
            if self.assets.is_none() {
                self.assets = Some(lycoris_session_assets::SourceAssets::open(&self.source)?.0);
            }
            let assets = self.assets.as_mut().unwrap();
            banks.push(
                assets
                    .prepare_native_sound_bank(bank, kind, id)?
                    .unwrap_or_else(|| NativeSoundBankAdmission::absent(bank, kind, id)),
            );
        }
        Ok(banks)
    }

    fn retained_music_transition_idle(&self) -> io::Result<bool> {
        let Some(owner) = self.lane.retained_title_sound() else {
            return Ok(true);
        };
        let control = owner
            .port()?
            .committed_control()?
            .ok_or_else(|| io::Error::other("Settings sound: no state"))?;
        Ok(control.phase == lycoris_engine::bgm_control::BgmPhase::Idle)
    }

    fn finish_effects_before_eof(&mut self) -> io::Result<()> {
        // The second exit state stays alive until the owned stop completes
        // its release/callback phases after the fade.
        if !self.retained_music_transition_idle()? {
            return Ok(());
        }
        if self.effects_completion.is_none()
            && let Some(tick) = self.last_sound_tick
        {
            self.effects_completion = self.lane.effects_complete_after(tick)?;
        }
        let completed = match self.effects_completion.as_ref().map(Receiver::try_recv) {
            None | Some(Ok(())) | Some(Err(TryRecvError::Disconnected)) => true,
            Some(Err(TryRecvError::Empty)) => false,
        };
        if completed {
            eprintln!(
                "settings.audio stage=menu-drain tick={} last_sound_tick={:?} effects_wait_ticks={}",
                self.tick, self.last_sound_tick, self.effects_wait_ticks,
            );
            self.closed = true;
            self.lane.complete();
        } else {
            self.effects_wait_ticks = self.effects_wait_ticks.saturating_add(1);
            if self.effects_wait_ticks >= EFFECT_DRAIN_LIMIT_TICKS {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Settings sounds not finished after 5 s",
                ));
            }
        }
        Ok(())
    }

    /// The exit stops only its own New Game BGM, over 45 Run frames. After
    /// the game's visual fade, keep the independent menu clock
    /// alive until its real effects and released voices finish. EOF then drains
    /// the queued final PCM before the paused caller can resume.
    pub fn close(&mut self) {
        if self.closed || self.close_ticks.is_some() {
            return;
        }
        self.stop_pending = self.new_game;
        self.close_ticks = Some(if self.new_game {
            NEW_GAME_STOP_TICKS
        } else {
            CAMP_CLOSE_TICKS
        });
    }

    pub fn closing_complete(&self) -> bool {
        self.closed
    }

    pub fn is_drained(&self) -> bool {
        self.closed && self.lane.is_drained()
    }

    pub fn set_paused(&self, paused: bool) -> io::Result<()> {
        if let Some(music) = &self.caller_music {
            music.set_paused(paused);
        }
        self.lane.set_title_sound_paused(paused)
    }

    /// Call after the last queued samples drain, or for an explicit abort.
    pub fn finish(&mut self) {
        self.closed = true;
        self.sounds.clear();
        self.effects_completion = None;
        self.lane.finish();
        self.caller_music = None;
    }
}

fn menu_audio_publication(
    tick: u64,
    start_bgm: bool,
    stop_bgm: bool,
    sounds: Vec<MenuSound>,
) -> AudioPublication {
    let mut kinds = Vec::with_capacity(sounds.len() + 2);
    if start_bgm {
        kinds.push(AudioRequestKind::BgmSet {
            bank: 0,
            music: INITIAL_SETTINGS_BGM,
            volume: INITIAL_SETTINGS_VOLUME,
            field_08: 0,
            field_0c: 0,
            flags: 0,
        });
        kinds.push(AudioRequestKind::BgmPlay { bank: 0 });
    }
    for sound in sounds {
        kinds.push(AudioRequestKind::SePlay {
            bank: 0,
            id: sound.id(),
            packed: 0,
            positional: false,
            in_world: false,
            spatial: None,
            params: SeParams {
                p5: 0,
                p6: 112,
                p7: 64,
                p8: 0,
            },
        });
    }
    if stop_bgm {
        kinds.push(AudioRequestKind::BgmStop {
            bank: 0,
            fade: u32::from(NEW_GAME_STOP_TICKS),
        });
    }
    AudioPublication {
        tick,
        generation: 0,
        sync: 1.0,
        requests: kinds
            .into_iter()
            .enumerate()
            .map(|(order, kind)| AudioRequestRecord {
                tick,
                generation: 0,
                order,
                kind,
            })
            .collect(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lycoris_audio::{
        playback_service::{
            AudioPlaybackService, BlockSink, ServiceConfig, SimulatedSink, SinkGap, SinkSubmit,
            SinkTotals, session_publication_channel,
        },
        recovery::LossCause,
        transport::StereoFrame,
    };
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };
    include!("../tests/unit/settings_audio/transition_tests.rs");
    include!("../tests/unit/settings_audio/camp_transition_tests.rs");

    /// Paces a test loop at one host tick per period against absolute
    /// deadlines. The simulated sink consumes on the wall clock, and a plain
    /// sleep overshoots on some hosts (about 4 ms per 16.7 ms on macOS), so
    /// fixed sleeps fall further behind each tick and read as missing frames.
    struct TickPacer {
        next: Instant,
        period: Duration,
    }

    impl TickPacer {
        fn new(period: Duration) -> Self {
            Self {
                next: Instant::now(),
                period,
            }
        }

        fn wait(&mut self) {
            self.next += self.period;
            std::thread::sleep(self.next.saturating_duration_since(Instant::now()));
        }
    }

    struct CaptureSink {
        sink: SimulatedSink,
        pcm: Arc<Mutex<Vec<StereoFrame>>>,
    }
    impl BlockSink for CaptureSink {
        fn advance(&mut self) {
            self.sink.advance();
        }
        fn generation(&self) -> u64 {
            self.sink.generation()
        }
        fn cursor(&self) -> u64 {
            self.sink.cursor()
        }
        fn consumed_timeline_sample(&self) -> u64 {
            self.sink.consumed_timeline_sample()
        }
        fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
            let report = self.sink.submit(generation, block)?;
            if report.accepted() {
                self.pcm.lock().unwrap().extend_from_slice(block);
            }
            Ok(report)
        }
        fn start(&mut self) -> io::Result<()> {
            self.sink.start()
        }
        fn pause(&mut self) -> io::Result<()> {
            self.sink.pause()
        }
        fn finish(&mut self) -> io::Result<bool> {
            self.sink.finish()
        }
        fn drained(&self) -> io::Result<bool> {
            self.sink.drained()
        }
        fn poll_loss(&mut self) -> Option<LossCause> {
            self.sink.poll_loss()
        }
        fn recover(&mut self, cause: LossCause) -> io::Result<SinkGap> {
            self.sink.recover(cause)
        }
        fn reprime_at(&mut self, sample: u64) -> io::Result<SinkGap> {
            self.sink.reprime_at(sample)
        }
        fn totals(&self) -> SinkTotals {
            self.sink.totals()
        }
        fn device_rate(&self) -> u32 {
            self.sink.device_rate()
        }
        fn playback_delay_micros(&self) -> u64 {
            self.sink.playback_delay_micros()
        }
        fn describe(&self) -> String {
            "isolated Camp cue PCM".to_owned()
        }
    }

    fn audio_for_lane(lane: AudioLane) -> SettingsAudio {
        SettingsAudio::with_lane(lane, false, Path::new(""))
    }

    /// A lane on a captured sink. It has no sound service, so it is silent.
    fn captured_lane() -> io::Result<(AudioLane, Arc<Mutex<Vec<StereoFrame>>>)> {
        let (sender, source, link) = session_publication_channel(1);
        let pcm = Arc::new(Mutex::new(Vec::new()));
        let sink = CaptureSink {
            sink: SimulatedSink::try_new(48_000, 48_000, 8192)?,
            pcm: Arc::clone(&pcm),
        };
        let service = AudioPlaybackService::start(
            ServiceConfig {
                block_frames: 800,
                poll_interval: Duration::from_micros(200),
                ..Default::default()
            },
            source,
            sink,
        )?;
        Ok((AudioLane::from_test_service(service, sender, link), pcm))
    }

    /// A menu Confirm followed by Back before the first host audio tick: the
    /// fifteen-tick close ends the lane, which then drains with no lost frame.
    #[test]
    fn immediate_back_closes_the_menu_lane_and_drains_it() -> io::Result<()> {
        let (lane, pcm) = captured_lane()?;
        let mut audio = audio_for_lane(lane);
        audio.queue(MenuSound::Confirm);
        audio.close();
        let mut pacer = TickPacer::new(Duration::from_nanos(16_666_667));
        for _ in 0..CAMP_CLOSE_TICKS {
            assert!(!audio.closing_complete());
            audio.tick()?;
            pacer.wait();
        }
        assert_eq!(audio.close_ticks, Some(0));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !audio.is_drained() {
            assert!(Instant::now() < deadline, "immediate Back did not drain");
            audio.tick()?;
            pacer.wait();
        }
        audio.finish();
        let report = audio.lane.test_service_report().unwrap();
        assert_eq!(report.totals.missing_frames, 0);
        assert_eq!(report.diagnostics.late_se, 0);
        assert_eq!(audio.lane.status().publication.requests_published, 1);
        let actual = pcm.lock().unwrap();
        assert_eq!(actual.len() as u64, report.totals.rendered_frames);
        assert!(actual.iter().all(|frame| *frame == [0, 0]));
        Ok(())
    }

    #[test]
    fn stalled_effects_completion_has_a_bounded_menu_clock_wait() -> io::Result<()> {
        let mut audio = audio_for_lane(AudioLane::detached("stalled test".to_owned()));
        let (_sender, receiver) = std::sync::mpsc::channel();
        audio.effects_completion = Some(receiver);
        audio.close_ticks = Some(0);
        for _ in 1..EFFECT_DRAIN_LIMIT_TICKS {
            audio.tick()?;
            assert!(!audio.closed);
        }
        assert_eq!(audio.tick().unwrap_err().kind(), io::ErrorKind::TimedOut);
        audio.finish();
        assert!(audio.is_drained());
        Ok(())
    }

    #[test]
    fn camp_cues_do_not_pause_restart_or_stop_the_callers_music() {
        let sounds = vec![
            MenuSound::Cursor,
            MenuSound::Confirm,
            MenuSound::Cancel,
            MenuSound::Warning,
            MenuSound::MenuOpen,
        ];
        let publication = menu_audio_publication(24, false, false, sounds);
        assert_eq!(publication.requests.len(), 5);
        for (order, (record, id)) in publication.requests.iter().zip([0, 1, 2, 3, 5]).enumerate() {
            assert_eq!(record.tick, 24);
            assert_eq!(record.order, order);
            assert!(matches!(
                record.kind,
                AudioRequestKind::SePlay {
                    bank: 0,
                    id: actual,
                    packed: 0,
                    positional: false,
                    params: SeParams { p5: 0, p6: 112, p7: 64, p8: 0 },
                    ..
                } if actual == id
            ));
        }
    }
}
