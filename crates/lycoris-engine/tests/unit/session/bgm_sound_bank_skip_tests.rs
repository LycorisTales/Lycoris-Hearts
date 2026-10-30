//! A native sound bank that cannot be prepared must not fail every Run.
use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    bgm_control::QualifiedBgmInit,
    bgm_service::{BgmClockCredit, BgmService, BgmServicePort},
    native_sound::{
        NativeSePlay, NativeSoundBankAdmission, NativeSoundCommand, NativeSoundPcm,
        NativeSoundProfile, NativeSoundStep, NativeSoundWork, RoomParameters,
    },
    world::audio::{SoundBankRequest, SoundBankSource},
};

/// Service protocol fixture: a silent driver that holds no banks.
#[derive(Debug)]
struct SilentSoundWork {
    profile: NativeSoundProfile,
    frame: u64,
}

impl NativeSoundWork for SilentSoundWork {
    fn profile(&self) -> &NativeSoundProfile {
        &self.profile
    }
    fn iop_frame(&self) -> u64 {
        self.frame
    }
    fn bank_prepared(&self, _: NativeSePlay) -> bool {
        false
    }
    fn bind_bank(&self, _: &NativeSoundBankAdmission) -> io::Result<Arc<dyn NativeSoundWork>> {
        Err(io::Error::other("silent fixture holds no sound banks"))
    }
    fn advance(
        &self,
        credit: &BgmClockCredit,
        _: &[(u64, NativeSoundCommand)],
    ) -> io::Result<NativeSoundStep> {
        let pcm: Arc<[[i16; 2]]> = vec![[0, 0]; 800].into();
        Ok(NativeSoundStep {
            next: Arc::new(Self {
                profile: self.profile.clone(),
                frame: credit.iop_frame,
            }),
            receipts: Vec::new(),
            output: NativeSoundPcm {
                ee_tick: credit.ee_tick,
                iop_frame: credit.iop_frame,
                service_serial: credit.serial,
                sha256: lycoris_formats::sac::work::pcm_hash(&pcm),
                pcm,
                alternate_pcm: None,
                speech_pcm: None,
                alternate_sha256: None,
                sounding_se: 0,
                sounding_voice: 0,
                writes: Arc::from([]),
            },
        })
    }
    fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        self.profile.fold_digest(word);
        word(self.frame as u32);
        word((self.frame >> 32) as u32);
    }
    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }
    fn validate(&self) -> io::Result<()> {
        Ok(())
    }
}

/// The provider fails the bank the way the ReMiX index did before the fix.
struct Assets(Arc<BgmService>);
impl EventAssets for Assets {
    fn bgm_service_port(&mut self) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        Ok(Some(self.0.clone()))
    }
    fn prepare_native_sound_bank(
        &mut self,
        _slot: i32,
        _kind: u8,
        _alias: u32,
    ) -> io::Result<Option<NativeSoundBankAdmission>> {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "native indexed sound extent exceeds source bounds",
        ))
    }
}

fn session(accuracy: AccuracyPolicy) -> io::Result<PlaybackSession> {
    let sound = SilentSoundWork {
        profile: NativeSoundProfile {
            libsd_sha256: [0; 32],
            driver_sha256: [[0; 32]; 3],
            rooms: [RoomParameters {
                mode: 0,
                depth: 0,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 100, 2500],
            }; 8],
            room_table_sha256: [0; 32],
        },
        frame: 0,
    };
    let port = Arc::new(BgmService::new_with_sound(
        QualifiedBgmInit::usa_small_ring(false),
        Arc::new(sound),
    )?);
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "sound-bank-skip".into(),
            build: GameBuild::Usa,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: [0x0144_5645u32, 0, 0, 0x0f, 0x0f, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    options.policy.accuracy = accuracy;
    let mut session = PlaybackSession::start(prepared, Box::new(Assets(port)), options)?;
    // An event SE bank the native owner already holds: every Run asks the
    // provider for it again before binding.
    session.world.audio.prepared_battle_banks[0] = Some(SoundBankSource {
        request: SoundBankRequest {
            slot: 1,
            alias: 515010,
            serial: 1,
        },
        content_digest: [0; 32],
        bytes: 16,
        sequence_count: Some(1),
    });
    Ok(session)
}

#[test]
fn preview_logs_an_unpreparable_sound_bank_and_stages_the_run() -> io::Result<()> {
    let mut session = session(AccuracyPolicy::Preview)?;
    session.prepare_and_stage_bgm_run()?;
    assert!(session.bgm_staged_run.is_some());
    let skipped: Vec<_> = session
        .world
        .preview_limitations
        .counts()
        .iter()
        .filter(|(key, _)| key.starts_with("RC04:"))
        .collect();
    assert_eq!(skipped.len(), 1);
    let (key, count) = skipped[0];
    assert_eq!(*count, 1);
    // The form names the source and carries no tick, so later Runs count
    // against this one entry instead of opening a new one each time.
    assert!(key.contains("native sound source 1/0/515010 preparation failed"));
    assert!(!key.contains("tick"));
    assert!(key.ends_with("sound bank skipped"));
    Ok(())
}

#[test]
fn strict_still_stops_on_an_unpreparable_sound_bank() -> io::Result<()> {
    let mut session = session(AccuracyPolicy::Strict)?;
    let error = session
        .prepare_and_stage_bgm_run()
        .expect_err("strict keeps the sound bank dependency a stop");
    assert!(
        error
            .to_string()
            .contains("native indexed sound extent exceeds source bounds")
    );
    assert!(session.world.preview_limitations.counts().is_empty());
    Ok(())
}
