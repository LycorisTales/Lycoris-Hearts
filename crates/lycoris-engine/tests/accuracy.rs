//! P00 strict-stop behavior at authored command and wait boundaries.
use crate::common;

use common::{command, evd, header};
use lycoris_core::GameBuild;
use lycoris_engine::{
    accuracy::{AccuracyPolicy, UnsupportedBehavior},
    session::PlaybackSession,
    world::{EventAssets, PlaybackPolicy},
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

fn script(commands: impl IntoIterator<Item = Vec<u32>>) -> Vec<u8> {
    let mut words = vec![0, 0];
    for command in commands {
        words.extend(command);
    }
    evd(&words)
}

fn session(
    commands: impl IntoIterator<Item = Vec<u32>>,
    accuracy: AccuracyPolicy,
) -> io::Result<PlaybackSession> {
    let policy = PlaybackPolicy {
        accuracy,
        ..PlaybackPolicy::default()
    };
    common::session_with(
        script(commands),
        common::FactsAssets::default(),
        GameBuild::Debug,
        policy,
    )
}

fn unsupported(error: &io::Error) -> &UnsupportedBehavior {
    assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
    error
        .get_ref()
        .and_then(|source| source.downcast_ref::<UnsupportedBehavior>())
        .expect("typed accuracy fault")
}

fn flag(id: u32) -> Vec<u32> {
    command(0x10, 0, &[id | (1 << 16)])
}

fn spatial_words(session: &PlaybackSession) -> Vec<u32> {
    let mut words = Vec::new();
    session
        .world()
        .audio
        .spatial
        .fold_digest(&mut |word| words.push(word));
    words
}

#[test]
fn strict_missing_commands_stop_at_last_complete_run_and_remain_inspectable() -> io::Result<()> {
    for (missing, finding, form) in [
        (
            command(0x1f, 0, &[0]),
            "SC21",
            "pause admission requires application and background lifecycle owners",
        ),
        (
            command(0x1e, 0, &[1]),
            "SC20",
            "packing source metadata is unowned",
        ),
    ] {
        let mut session = session(
            [flag(501), missing.clone(), flag(502)],
            AccuracyPolicy::Strict,
        )?;
        session.run()?;
        assert_eq!(session.tick().0, 1);
        assert!(session.interpreter().flags.get(501));
        assert!(!session.interpreter().flags.get(502));
        let digest = session.last_digest().to_owned();
        let history = session.history().ticks().collect::<Vec<_>>();
        let checkpoint = session.checkpoints().initial().expect("initial checkpoint");
        assert_eq!(checkpoint.tick, 0);

        let error = session
            .run()
            .expect_err("missing native behavior must stop");
        let fault = unsupported(&error);
        assert_eq!(fault.finding, finding, "{fault:?}");
        assert_eq!(fault.form, form);
        assert_eq!(fault.opcode, Some(missing[0] as u8));
        assert_eq!(fault.offset, Some(20));
        assert_eq!(fault.tick, 2);
        assert_eq!(fault.slot, Some(0));
        assert_eq!(fault.script, Some(1));
        assert_eq!(session.accuracy_stop(), Some(fault));
        assert_eq!(session.tick().0, 1);
        assert_eq!(session.world().tick(), 1);
        assert_eq!(session.last_digest(), digest);
        assert_eq!(session.history().ticks().collect::<Vec<_>>(), history);
        assert!(session.interpreter().flags.get(501));
        assert!(!session.interpreter().flags.get(502));
        assert!(session.checkpoints().initial().is_some());
        assert!(
            session.latest().is_some(),
            "last completed picture remains inspectable"
        );

        for _ in 0..2 {
            let repeated = session.run().expect_err("stopped session cannot advance");
            assert_eq!(unsupported(&repeated), fault);
            assert_eq!(session.tick().0, 1);
            assert_eq!(session.history().ticks().collect::<Vec<_>>(), history);
        }
    }
    Ok(())
}

#[test]
fn preview_explicitly_continues_past_missing_commands() -> io::Result<()> {
    for missing in [command(0x1f, 0, &[0]), command(0x1e, 0, &[1])] {
        let mut session = session([flag(501), missing, flag(502)], AccuracyPolicy::Preview)?;
        for _ in 0..3 {
            session.run()?;
        }
        assert!(session.interpreter().flags.get(502));
        assert!(session.accuracy_stop().is_none());
    }
    Ok(())
}

#[test]
fn strict_keeps_live_listener_forms_and_native_no_store_form() -> io::Result<()> {
    let mut session = session(
        [
            command(0x79, 5, &[1f32.to_bits(), 2f32.to_bits(), 3f32.to_bits()]),
            command(0x79, 4, &[]),
            command(0x4c, 0, &[1]),
            flag(503),
        ],
        AccuracyPolicy::Strict,
    )?;
    let initial = spatial_words(&session);
    session.run()?;
    let direct = spatial_words(&session);
    assert_ne!(
        direct, initial,
        "direct listener coordinates replace the native default camera listener"
    );
    assert_eq!(direct.first(), Some(&5));
    session.run()?;
    let camera = spatial_words(&session);
    assert_ne!(
        camera, direct,
        "camera listener replaces the direct listener"
    );
    assert_eq!(camera.first(), Some(&4));
    session.run()?;
    assert_eq!(
        spatial_words(&session),
        camera,
        "0x4c flag 1 is native no-store"
    );
    session.run()?;
    assert!(session.interpreter().flags.get(503));
    assert!(session.accuracy_stop().is_none());
    Ok(())
}

fn wait_script(kind: u8, flags: u16) -> Vec<Vec<u32>> {
    vec![
        command(0x03, 0, &[u32::from(kind) | (u32::from(flags) << 16)]),
        flag(504),
    ]
}

#[test]
fn owned_vibration_wait_observes_task9_stop_on_the_following_run() -> io::Result<()> {
    use lycoris_engine::vibration::{MotorPair, VibState};

    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        // Direct Play and the wait are admitted together; task9 follows scripts.
        let mut commands = vec![vec![header(0x83, 1, 0, true), 0x0002_00c8]];
        commands.extend(wait_script(8, 0));
        let mut session = session(commands, accuracy)?;
        session.run()?;
        let waiting = session.interpreter().slot(0).unwrap().triggers;
        assert!(waiting.iter().flatten().any(|record| record.kind == 8));
        assert_eq!(session.world().vibration.player.state, VibState::Playing);
        assert_eq!(
            session.world().vibration.requested_pair(),
            MotorPair::default()
        );

        session.run()?;
        assert_eq!(session.world().vibration.player.state, VibState::Playing);
        assert!(!session.interpreter().flags.get(504));
        assert_eq!(session.interpreter().slot(0).unwrap().triggers, waiting);
        session.run()?;
        assert_eq!(session.world().vibration.player.state, VibState::Stopped);
        assert!(!session.interpreter().flags.get(504));
        assert_eq!(session.interpreter().slot(0).unwrap().triggers, waiting);

        session.run()?;
        assert!(session.interpreter().flags.get(504));
        assert!(session.accuracy_stop().is_none());
    }
    Ok(())
}

#[test]
fn strict_reserved_loading_bits_hold_while_preview_can_clear() -> io::Result<()> {
    for mask in [0x0800, 0x4000] {
        let mut strict = session(wait_script(2, mask), AccuracyPolicy::Strict)?;
        strict.run()?;
        for _ in 0..3 {
            strict.run()?;
            assert!(!strict.interpreter().flags.get(504));
            assert!(
                strict
                    .interpreter()
                    .slot(0)
                    .unwrap()
                    .triggers
                    .iter()
                    .flatten()
                    .any(|record| record.kind == 2 && record.flags & mask != 0)
            );
        }
        let mut preview = session(wait_script(2, mask), AccuracyPolicy::Preview)?;
        preview.run()?;
        preview.run()?;
        assert!(preview.interpreter().flags.get(504));
    }
    Ok(())
}

#[test]
fn strict_same_run_missing_command_rolls_back_earlier_valid_mutation() -> io::Result<()> {
    let words = vec![
        header(0x10, 1, 0, true),
        501 | (1 << 16),
        header(0x1f, 1, 0, true),
        0,
        header(0x10, 1, 0, false),
        502 | (1 << 16),
    ];
    let mut session = common::session_with(
        evd(&[vec![0, 0], words].concat()),
        common::FactsAssets::default(),
        GameBuild::Debug,
        PlaybackPolicy::default(),
    )?;
    let before_counts = *session.interpreter().opcode_counts();
    let before_digest = session.last_digest().to_owned();
    let error = session
        .run()
        .expect_err("unknown pause admission stops the whole Run");
    let fault = unsupported(&error);
    assert_eq!(fault.finding, "SC21");
    assert_eq!(fault.tick, 1);
    assert_eq!(fault.offset, Some(20));
    assert_eq!(session.tick().0, 0);
    assert_eq!(session.world().tick(), 0);
    assert!(!session.interpreter().flags.get(501));
    assert!(!session.interpreter().flags.get(502));
    assert_eq!(*session.interpreter().opcode_counts(), before_counts);
    assert_eq!(session.last_digest(), before_digest);
    assert!(session.history().ticks().next().is_none());
    Ok(())
}

#[test]
fn stopped_fault_survives_transcript_reconstruction() -> io::Result<()> {
    let commands = [flag(501), command(0x1f, 0, &[0]), flag(502)];
    let mut original = session(commands.clone(), AccuracyPolicy::Strict)?;
    original.run()?;
    let stopped = original
        .run()
        .expect_err("pause gate lacks its native owner");
    let fault = unsupported(&stopped).clone();
    let transcript = original.export_replay_transcript();
    assert_eq!(transcript.accuracy_stop.as_ref(), Some(&fault));

    let mut restored = session(commands, AccuracyPolicy::Strict)?;
    restored.install_replay_transcript(transcript)?;
    while restored.replay_transcript_target().is_some() {
        restored.replay_transcript_step()?;
    }
    assert_eq!(restored.tick().0, 1);
    assert_eq!(restored.accuracy_stop(), Some(&fault));
    assert!(restored.interpreter().flags.get(501));
    assert!(!restored.interpreter().flags.get(502));
    let repeated = restored.run().expect_err("restored stop remains sticky");
    assert_eq!(unsupported(&repeated), &fault);
    assert_eq!(restored.tick().0, 1);
    Ok(())
}

#[derive(Clone)]
struct ReadinessAssets {
    ready: Arc<AtomicBool>,
    script_lookups: Arc<AtomicUsize>,
    child: Arc<[u8]>,
}

impl EventAssets for ReadinessAssets {
    fn script_file_ready(&mut self, file: i32) -> io::Result<Option<bool>> {
        assert_eq!(file, 7);
        Ok(Some(self.ready.load(Ordering::SeqCst)))
    }

    fn event_script(&mut self, file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        assert_eq!((file, script), (7, 2));
        self.script_lookups.fetch_add(1, Ordering::SeqCst);
        Ok(Some(self.child.clone()))
    }
}

fn readiness_session(assets: ReadinessAssets) -> io::Result<PlaybackSession> {
    common::session_with(
        script([
            // Reserve the new file's child before Run retires the entry0
            // parent at the native file-replacement boundary.
            vec![header(0x06, 1, 0, true), 7],
            command(0x04, 1, &[2]),
            command(0x00, 0, &[]),
        ]),
        assets,
        GameBuild::Debug,
        PlaybackPolicy::default(),
    )
}

#[test]
fn deferred_mode_one_slot_survives_transcript_until_provider_ready() -> io::Result<()> {
    let ready = Arc::new(AtomicBool::new(false));
    let lookups = Arc::new(AtomicUsize::new(0));
    let assets = ReadinessAssets {
        ready: ready.clone(),
        script_lookups: lookups.clone(),
        child: Arc::from(script([flag(505), command(0x00, 0, &[])])),
    };
    let mut original = readiness_session(assets.clone())?;
    for _ in 0..4 {
        original.run()?;
    }
    assert!(!original.interpreter().flags.get(505));
    assert_eq!(lookups.load(Ordering::SeqCst), 0);
    assert!(
        original
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.script_number == 2 && slot.defaults.status & 0x40 != 0)
    );
    let transcript = original.export_replay_transcript();

    let mut restored = readiness_session(assets)?;
    restored.install_replay_transcript(transcript)?;
    while restored.replay_transcript_target().is_some() {
        restored.replay_transcript_step()?;
    }
    assert_eq!(restored.tick().0, 4);
    assert_eq!(lookups.load(Ordering::SeqCst), 0);
    assert!(!restored.interpreter().flags.get(505));
    assert!(
        restored
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.script_number == 2 && slot.defaults.status & 0x40 != 0)
    );
    ready.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        restored.run()?;
        if restored.interpreter().flags.get(505) {
            break;
        }
    }
    assert!(restored.interpreter().flags.get(505));
    assert_eq!(
        lookups.load(Ordering::SeqCst),
        1,
        "deferred child resolves once"
    );
    Ok(())
}

#[test]
fn unsupported_seek_keeps_the_previous_complete_picture_and_state() -> io::Result<()> {
    let mut playback = session(
        [flag(501), command(0x1f, 0, &[0]), flag(502)],
        AccuracyPolicy::Strict,
    )?;
    playback.run()?;
    let digest = playback.last_digest().to_owned();
    let ticks = playback.history().ticks().collect::<Vec<_>>();
    let error = playback
        .seek(lycoris_core::Tick(3), |_| false)
        .expect_err("replay must stop at unowned pause gate");
    assert_eq!(unsupported(&error).finding, "SC21");
    assert_eq!(playback.tick().0, 1);
    assert_eq!(playback.last_digest(), digest);
    assert_eq!(playback.history().ticks().collect::<Vec<_>>(), ticks);
    assert!(playback.latest().is_some());
    assert!(playback.interpreter().flags.get(501));
    assert!(!playback.interpreter().flags.get(502));
    assert!(playback.run().is_err());
    Ok(())
}

#[test]
fn strict_unanswered_condition_and_inversion_cannot_choose_a_branch() -> io::Result<()> {
    for kind in [0x0fu32, 0x8f] {
        let mut playback = session(
            [command(0x02, 0, &[kind << 24, 0, 0]), flag(509)],
            AccuracyPolicy::Strict,
        )?;
        let error = playback
            .run()
            .expect_err("unowned system condition cannot choose either branch");
        assert_eq!(unsupported(&error).finding, "SC08");
        assert_eq!(unsupported(&error).opcode, Some(2));
        assert_eq!(playback.tick().0, 0);
        assert!(!playback.interpreter().flags.get(509));
    }
    Ok(())
}

#[test]
fn strict_camera_wait_stop_retains_installed_wait_and_last_committed_tick() -> io::Result<()> {
    for flags in [2, 4, 6] {
        let mut strict = session(wait_script(5, flags), AccuracyPolicy::Strict)?;
        strict.run()?;
        let before = strict.interpreter().slot(0).unwrap().triggers;
        let error = strict.run().expect_err("unowned camera wait cannot settle");
        let fault = unsupported(&error);
        assert_eq!(fault.finding, "SC12");
        assert_eq!(fault.opcode, Some(3));
        assert_eq!(strict.tick().0, 1);
        assert!(!strict.interpreter().flags.get(504));
        assert_eq!(strict.interpreter().slot(0).unwrap().triggers, before);
    }
    Ok(())
}

#[test]
fn asynchronous_consumer_stop_is_sticky_and_survives_capture() -> io::Result<()> {
    let commands = vec![flag(501), flag(502)];
    let mut original = session(commands.clone(), AccuracyPolicy::Strict)?;
    original.run()?;
    let fault = UnsupportedBehavior::new("MA05", "sequence channel 2 unsupported modulation", 1);
    original.halt_for_accuracy(fault.clone());
    original.halt_for_accuracy(UnsupportedBehavior::new("IN01", "later fault", 1));
    assert_eq!(original.accuracy_stop(), Some(&fault));
    assert_eq!(unsupported(&original.run().unwrap_err()), &fault);
    assert_eq!(original.tick().0, 1);
    assert!(!original.interpreter().flags.get(502));
    let transcript = original.export_replay_transcript();
    let mut restored = session(commands.clone(), AccuracyPolicy::Strict)?;
    restored.install_replay_transcript(transcript)?;
    while restored.replay_transcript_target().is_some() {
        restored.replay_transcript_step()?;
    }
    assert_eq!(restored.accuracy_stop(), Some(&fault));
    assert_eq!(restored.tick().0, 1);
    assert!(restored.run().is_err());

    let mut preview = session(commands, AccuracyPolicy::Preview)?;
    preview.halt_for_accuracy(fault);
    preview.run()?;
    assert!(preview.accuracy_stop().is_none());
    Ok(())
}
