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

#[test]
fn preview_steps_over_a_command_it_cannot_read_and_keeps_playing() -> io::Result<()> {
    // The middle flag command declares no operand word but its handler reads
    // one: Strict stops, Preview logs RC01 and runs the next command.
    let words = vec![
        header(0x10, 1, 0, true),
        501 | (1 << 16),
        header(0x10, 0, 0, true),
        header(0x10, 1, 0, false),
        502 | (1 << 16),
    ];
    let script = evd(&[vec![0, 0], words].concat());
    let start = |accuracy| {
        common::session_with(
            script.clone(),
            common::FactsAssets::default(),
            GameBuild::Debug,
            PlaybackPolicy {
                accuracy,
                ..PlaybackPolicy::default()
            },
        )
    };

    let mut strict = start(AccuracyPolicy::Strict)?;
    assert!(
        strict.run().is_err(),
        "Strict still stops on the bad command"
    );

    let mut preview = start(AccuracyPolicy::Preview)?;
    preview.run()?;
    assert!(preview.interpreter().flags.get(501));
    assert!(
        preview.interpreter().flags.get(502),
        "the command after the bad one still runs"
    );
    assert!(
        preview.diagnostics().iter().any(|event| {
            event.code == "accuracy.preview.fallback" && event.message.contains("code=RC01")
        }),
        "the skipped command is logged"
    );
    Ok(())
}
