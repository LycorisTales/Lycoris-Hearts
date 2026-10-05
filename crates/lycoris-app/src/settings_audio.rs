//! The initial-settings sound owner, driven by the host's 60 Hz menu Run.
//!
//! USA CInitialSetting::state_Loading (0x417FB0) owns BGM 0x26 only
//! during New Game. Camp Settings retains the caller's music and opening SE
//! decoder through its native fade and the paused-world audio hold.

use crate::{
    audio_lane::{AudioLane, AudioOptions, SettingsMusicHold},
    media_output::MediaOutputClient,
};
use lycoris_engine::world::audio::{
    AudioPublication, AudioRequestKind, AudioRequestRecord, SeParams,
};
use std::{
    io,
    path::Path,
    sync::mpsc::{Receiver, TryRecvError},
};

/// USA CCampSound (0x2F78C0..0x2F8F40), resident KEEPSE bank zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSound {
    Cursor,
    Confirm,
    Cancel,
    Warning,
    WindowMove,
}

impl MenuSound {
    pub const fn id(self) -> u32 {
        match self {
            Self::Cursor => 0,
            Self::Confirm => 1,
            Self::Cancel => 2,
            Self::Warning => 3,
            Self::WindowMove => 15,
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
}

impl SettingsAudio {
    /// The title selection already published its native cue. Keep that same
    /// decoder, queued PCM and publication stream through initial Settings.
    pub fn from_title_audio(mut lane: AudioLane, source: &Path) -> io::Result<Self> {
        lane.continue_from_next_tick()?;
        lane.set_title_sound_paused(false)?;
        let prepared_title_music = if lane.retained_title_sound().is_some() {
            use lycoris_engine::world::EventAssets;
            // Initial Settings selects a new SAC (USA417FB0); the
            // retained owner still owns the source clock and KEEP0.
            // Prepare immutable bytes only, without creating a service.
            let (mut assets, _, _) = lycoris_session_assets::SourceAssets::open(source)?;
            Some(
                assets
                    .prepare_bgm_source(INITIAL_SETTINGS_BGM)?
                    .ok_or_else(|| {
                        io::Error::other("native initial-settings music source is unavailable")
                    })?,
            )
        } else {
            None
        };
        eprintln!(
            "settings.audio stage=title-handoff retained=true replayed_confirm=0 {}",
            lane.counters().summary()
        );
        let mut audio = Self::with_lane(lane, true);
        audio.prepared_title_music = prepared_title_music;
        // This fence also covers the already-published selection cue if Back
        // is accepted before Settings has published another menu sound.
        audio.last_sound_tick = Some(0);
        Ok(audio)
    }

    pub(crate) fn retain_caller_music(&mut self, hold: Option<SettingsMusicHold>) {
        // This is the caller's existing decoder, including the native Camp
        // TopConfirm already sounding before the Settings child was admitted.
        self.caller_music = hold;
    }

    fn with_lane(lane: AudioLane, new_game: bool) -> Self {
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
        }
    }
    pub fn open(
        source: &Path,
        options: &AudioOptions,
        media: MediaOutputClient,
        new_game: bool,
    ) -> Self {
        // Settings has one music/effects source and never needs the optional
        // dual-language recording endpoint or a spoken asset override.
        let mut menu_options = options.clone();
        menu_options.voice_source_2 = None;
        menu_options.device_2 = None;
        menu_options.primary_voice_source = None;
        let lane = if new_game {
            AudioLane::attach_source_to_output(source, false, &menu_options, 0, media)
        } else {
            // This leaves the caller's event/movie token and buffered media
            // intact. Attaching another ordinary event lane would replace it.
            AudioLane::attach_menu_source_to_output(source, false, &menu_options, 0, media)
        };
        Self::with_lane(lane, new_game)
    }

    pub fn queue(&mut self, sound: MenuSound) {
        if !self.closed {
            self.sounds.push(sound);
        }
    }

    /// Publish exactly once per host menu tick, including the closing fade.
    pub fn tick(&mut self) -> io::Result<()> {
        if self.closed {
            return Ok(());
        }
        // USA418000 waits for RadiSound+68 before replacing title
        // music. Ordinary Sound Runs still finish the pending stop.
        let opening_ready = !self.opening_pending
            || self.close_ticks.is_some()
            || self.retained_music_transition_idle()?;
        let opening = self.opening_pending && opening_ready;
        if opening {
            self.opening_pending = false;
        }
        let start_bgm = self.new_game && opening && self.close_ticks.is_none();
        let stopping = std::mem::take(&mut self.stop_pending);
        let publication = menu_audio_publication(
            self.tick,
            start_bgm,
            // USA417F5C stops only after Settings selected its music.
            // A retained admission still waiting for Idle is not owned.
            self.new_game && stopping && self.prepared_title_music.is_none(),
            std::mem::take(&mut self.sounds),
        );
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
        if let Some(prepared) = start_bgm
            .then(|| self.prepared_title_music.take())
            .flatten()
        {
            // Bind the new immutable SAC at the existing owner's
            // joined Run boundary; requests are committed only once.
            self.lane
                .retained_title_sound()
                .ok_or_else(|| io::Error::other("prepared settings music lost its native owner"))?
                .publish(&publication, None, vec![prepared], None)?;
        } else {
            self.lane.publish_title_sound(&publication)?;
        }
        self.tick = self
            .tick
            .checked_add(1)
            .ok_or_else(|| io::Error::other("settings audio tick overflow"))?;
        if let Some(remaining) = &mut self.close_ticks {
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 {
                self.finish_effects_before_eof()?;
            }
        }
        Ok(())
    }

    fn retained_music_transition_idle(&self) -> io::Result<bool> {
        let Some(owner) = self.lane.retained_title_sound() else {
            return Ok(true);
        };
        let control = owner
            .port()?
            .committed_control()?
            .ok_or_else(|| io::Error::other("retained settings sound has no committed control"))?;
        Ok(control.phase == lycoris_engine::bgm_control::BgmPhase::Idle)
    }

    fn finish_effects_before_eof(&mut self) -> io::Result<()> {
        // USA417EC4 keeps Exit2 alive until the owned native stop
        // completes its release/callback phases after the fade.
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
                    "settings sound effects did not finish within five seconds of menu ticks",
                ));
            }
        }
        Ok(())
    }

    /// USA state_Exit (0x417F20) stops only its own New Game BGM, over 45 Run
    /// frames. After the native visual fade, keep the independent menu clock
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
        bank::{SeBank, SeBankSet},
        playback_service::{
            AudioAssets, AudioPlaybackService, AudioRequestKind as ServiceRequest, BlockSink,
            ServiceConfig, SimulatedSink, SinkGap, SinkSubmit, SinkTotals, session_batch,
            session_publication_channel,
        },
        recovery::LossCause,
        se_schedule::ScheduledRequest,
        timeline::AudioTimeline,
        transport::StereoFrame,
    };
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };
    include!("../tests/unit/settings_audio/transition_tests.rs");
    include!("../tests/unit/settings_audio/camp_transition_tests.rs");
    include!("../tests/unit/settings_audio/retained_native_tests.rs");

    fn submit_to_timeline(timeline: &mut AudioTimeline<'_>, audio: &AudioPublication) {
        for request in session_batch(audio).requests {
            let ServiceRequest::Se(kind) = request.kind else {
                panic!("this cue fixture contains only SE requests");
            };
            assert!(
                timeline
                    .submit_se(ScheduledRequest {
                        tick: request.tick,
                        order: request.order,
                        request: kind,
                    })
                    .is_none()
            );
        }
    }

    fn timeline() -> AudioTimeline<'static> {
        AudioTimeline::try_new(48_000, 60, 1, 800).unwrap()
    }

    /// Two ids share a finite thirty-six-frame note. Its looping ADPCM body
    /// sounds across several PCM blocks, so pausing its producer at entry
    /// would leave an audible continuation rather than a one-block impulse.
    fn confirm_bank() -> io::Result<SeBank> {
        let mut bytes = vec![0u8; 0xc0];
        bytes[..4].copy_from_slice(b"SEQW");
        for (at, value) in [
            (0x04, 0x50u32),
            (0x14, 0x30),
            (0x20, u32::MAX),
            (0x24, 12),
            (0x28, 12),
            (0x2c, 0x18),
            (0x38, 4),
            (0x54, 0x70),
            (0x58, 0x40),
            (0x5c, 0x20),
            (0x64, 0x30),
            (0x68, 0x0001_0001),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[0x34..0x38].copy_from_slice(&[64, 1, 75, 1]);
        bytes[0x3c..0x43].copy_from_slice(&[60, 36, 127, 0xb0, 0, 0x7f, 0]);
        bytes[0x50..0x54].copy_from_slice(b"WAV ");
        bytes[0x70..0x72].copy_from_slice(&0x20u16.to_le_bytes());
        bytes[0x74..0x76].copy_from_slice(&(-1i16).to_le_bytes());
        bytes[0x7c..0x82].copy_from_slice(&[0, 127, 0, 127, 64, 64]);
        for (index, block) in bytes[0x90..].as_chunks_mut::<16>().0.iter_mut().enumerate() {
            block.fill(0x77);
            block[0] = 0;
            block[1] = match index {
                0 => 4,
                2 => 3,
                _ => 0,
            };
        }
        SeBank::load(0, "Camp confirm regression", bytes)
    }

    struct CaptureSink {
        sink: SimulatedSink,
        pcm: Arc<Mutex<Vec<StereoFrame>>>,
        muted: bool,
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
                let mut pcm = self.pcm.lock().unwrap();
                if self.muted {
                    pcm.extend(std::iter::repeat_n([0, 0], block.len()));
                } else {
                    pcm.extend_from_slice(block);
                }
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
        SettingsAudio {
            lane,
            prepared_title_music: None,
            caller_music: None,
            tick: 0,
            new_game: false,
            opening_pending: true,
            stop_pending: false,
            close_ticks: None,
            last_sound_tick: None,
            effects_completion: None,
            effects_wait_ticks: 0,
            closed: false,
            sounds: Vec::new(),
        }
    }

    fn assert_immediate_close_preserves_full_menu_cue(bank: SeBank, muted: bool) -> io::Result<()> {
        let (sender, source, link) = session_publication_channel(1);
        let pcm = Arc::new(Mutex::new(Vec::new()));
        let sink = CaptureSink {
            sink: SimulatedSink::try_new(48_000, 48_000, 8192)?,
            pcm: Arc::clone(&pcm),
            muted,
        };
        let mut assets = AudioAssets::default();
        assets.banks.insert(bank.clone());
        let service = AudioPlaybackService::start(
            ServiceConfig {
                block_frames: 800,
                poll_interval: Duration::from_micros(200),
                ..Default::default()
            },
            assets,
            source,
            sink,
        )?;
        let mut audio = audio_for_lane(AudioLane::from_test_service(service, sender, link));
        audio.queue(MenuSound::Confirm);
        // A later menu Confirm is followed by Back before the first host audio
        // tick. Its independent fifteen-tick close must still drain the cue.
        audio.close();
        for _ in 0..CAMP_CLOSE_TICKS {
            audio.tick()?;
            std::thread::sleep(Duration::from_nanos(16_666_667));
        }
        assert_eq!(audio.close_ticks, Some(0));
        assert!(
            !audio.closing_complete(),
            "the visual close clipped the last menu cue"
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        while !audio.is_drained() {
            assert!(Instant::now() < deadline, "immediate Back did not drain");
            audio.tick()?;
            std::thread::sleep(Duration::from_nanos(16_666_667));
        }
        audio.finish();
        let report = audio.lane.test_service_report().unwrap();
        assert_eq!(report.totals.missing_frames, 0);
        let actual = pcm.lock().unwrap();
        assert_eq!(actual.len() as u64, report.totals.rendered_frames);
        let mut reference = timeline();
        let mut banks = SeBankSet::new();
        banks.insert(bank);
        submit_to_timeline(
            &mut reference,
            &menu_audio_publication(0, false, false, vec![MenuSound::Confirm]),
        );
        let mut expected = Vec::new();
        let mut sounding_blocks = 0;
        for _ in 0..(actual.len() / 800) {
            let mut block = [0i16; 1600];
            let rendered = reference.render_tick(&banks, &mut block)?;
            sounding_blocks += usize::from(rendered.se.peak > 0);
            expected.extend(block.as_chunks::<2>().0.iter().copied());
        }
        assert!(sounding_blocks > usize::from(CAMP_CLOSE_TICKS));
        assert_eq!(reference.se_synth().playing(), 0);
        assert_eq!(reference.se_synth().busy_voices(), 0);
        if muted {
            assert!(actual.iter().all(|frame| *frame == [0, 0]));
        } else {
            assert_eq!(
                *actual, expected,
                "immediate Back lost or repeated cue samples"
            );
        }
        eprintln!(
            "immediate Camp Back: muted={muted} sounding_blocks={sounding_blocks} rendered_frames={}",
            actual.len()
        );
        Ok(())
    }

    #[test]
    fn immediate_back_drains_the_last_menu_cue_including_muted_output() -> io::Result<()> {
        for muted in [false, true] {
            assert_immediate_close_preserves_full_menu_cue(confirm_bank()?, muted)?;
        }
        Ok(())
    }

    #[test]
    fn disabled_or_unavailable_menu_output_does_not_hold_back() -> io::Result<()> {
        for reason in ["disabled by preference", "selected endpoint unavailable"] {
            let mut audio = audio_for_lane(AudioLane::detached(reason.to_owned()));
            audio.queue(MenuSound::Confirm);
            audio.close();
            for _ in 0..CAMP_CLOSE_TICKS {
                audio.tick()?;
            }
            assert!(audio.is_drained());
            assert_eq!(audio.tick, u64::from(CAMP_CLOSE_TICKS));
        }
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
    fn camp_opening_provenance_preserves_identical_script_cues_and_native_journal() -> io::Result<()>
    {
        let mut native = menu_audio_publication(
            72,
            false,
            false,
            vec![
                MenuSound::Cursor,
                MenuSound::Confirm,
                MenuSound::Confirm,
                MenuSound::Cancel,
            ],
        );
        native.camp_settings_opening_order = Some(1);
        let original = native.clone();
        let caller_batch = session_batch(&native);
        assert_eq!(caller_batch.requests.len(), native.requests.len());
        assert_eq!(
            caller_batch
                .requests
                .iter()
                .map(|request| request.order)
                .collect::<Vec<_>>(),
            vec![0, 1, 2, 3],
            "the original TopConfirm and identical script Confirm keep their orders"
        );
        let mut banks = SeBankSet::new();
        banks.insert(confirm_bank()?);
        let mut caller = timeline();
        let mut reference = timeline();
        let mut unmarked = native.clone();
        unmarked.camp_settings_opening_order = None;
        submit_to_timeline(&mut caller, &native);
        submit_to_timeline(&mut reference, &unmarked);
        for _ in 0..180 {
            let mut actual = [0i16; 1600];
            let mut expected = [0i16; 1600];
            caller.render_tick(&banks, &mut actual)?;
            reference.render_tick(&banks, &mut expected)?;
            assert_eq!(
                actual, expected,
                "Camp provenance changed native caller audio"
            );
        }
        assert_eq!(native, original);
        assert_eq!(native.camp_settings_opening_order, Some(1));
        Ok(())
    }

    #[test]
    fn new_game_owns_only_the_original_initial_settings_track() {
        let opening = menu_audio_publication(0, true, false, vec![MenuSound::Confirm]);
        assert!(matches!(
            opening.requests[0].kind,
            AudioRequestKind::BgmSet {
                bank: 0,
                music: 0x26,
                volume: 0x61A8,
                field_08: 0,
                field_0c: 0,
                flags: 0,
            }
        ));
        assert!(matches!(
            opening.requests[1].kind,
            AudioRequestKind::BgmPlay { bank: 0 }
        ));
        let closing = menu_audio_publication(27, false, true, vec![MenuSound::Cancel]);
        assert!(matches!(
            closing.requests[1].kind,
            AudioRequestKind::BgmStop { bank: 0, fade: 45 }
        ));
    }

    #[test]
    fn camp_cues_do_not_pause_restart_or_stop_the_callers_music() {
        let sounds = vec![
            MenuSound::Cursor,
            MenuSound::Confirm,
            MenuSound::Cancel,
            MenuSound::Warning,
            MenuSound::WindowMove,
        ];
        let publication = menu_audio_publication(24, false, false, sounds);
        assert_eq!(publication.requests.len(), 5);
        for (order, (record, id)) in publication
            .requests
            .iter()
            .zip([0, 1, 2, 3, 15])
            .enumerate()
        {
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
