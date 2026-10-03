//! BGM state inherited from a selected field map before its event exists.
use crate::common;
use lycoris_core::Tick;
use lycoris_engine::{
    entry_bgm::{EntryBgmScan, scan_map_script},
    flags::EventFlags,
    session::PlaybackSession,
    trigger_entry::{TriggerKind, TriggerMapEntry, TriggerMapOrigin},
    world::{AudioRequestKind, EventAssets, PlaybackPolicy},
};
use std::{io, sync::Arc};

fn field_setup(block: &[(u8, u8, Vec<u32>)]) -> Vec<u8> {
    let mut words = vec![0, 0];
    let displacement: usize = block
        .iter()
        .map(|(_, _, operands)| 1 + operands.len())
        .sum();

    words.extend(common::command(
        0x02,
        0,
        &[0x8100_0000 | displacement as u32, 0, 0],
    ));
    for (opcode, argument, operands) in block {
        words.extend(common::command(*opcode, *argument, operands));
    }
    words.extend(common::command(0x00, 0, &[]));
    common::evd(&words)
}

fn music_41_setup() -> Vec<u8> {
    field_setup(&[
        (0x70, 0, vec![0x61a8_0029, 30]),
        (0x71, 0, vec![]),
        // Control flow after Play cannot bypass an already executed prefix.
        (0x02, 0, vec![0]),
    ])
}

fn clear_flags() -> EventFlags {
    EventFlags::from_words([0; 256])
}

fn scan(payload: &[u8], flags: &EventFlags) -> io::Result<EntryBgmScan> {
    scan_map_script(payload, flags, &mut |mode, script| {
        Ok((mode == 3 && script == 297).then(|| Arc::from(common::evd(&[0, 0, 0]))))
    })
}

#[test]
fn one_flag_resolved_set_then_play_is_the_inherited_state() -> io::Result<()> {
    let EntryBgmScan::Ready(bgm) = scan(&music_41_setup(), &clear_flags())? else {
        panic!("one flag-resolved Set/Play pair should be ready")
    };
    assert_eq!((bgm.bank, bgm.music, bgm.volume), (0, 41, 25_000));
    assert_eq!((bgm.field_08, bgm.field_0c, bgm.flags), (30, 0, 0));
    assert!(bgm.set_offset < bgm.play_offset);
    Ok(())
}

#[test]
fn flag_zero_is_forced_to_the_pre_event_value() -> io::Result<()> {
    let mut flags = clear_flags();
    flags.set(0, true);
    assert!(matches!(
        scan(&music_41_setup(), &flags)?,
        EntryBgmScan::Ready(_)
    ));
    Ok(())
}

#[test]
fn resolvable_map_helper_guard_uses_the_selected_map_provider() -> io::Result<()> {
    let mut words = vec![0, 0];
    // Inverted CheckCondition_0A: skip the two-word start when mode-3 script
    // 297 is absent. word1 byte 7 = 0x90 is the literal resolvability arm.
    words.extend(common::command(
        0x02,
        0,
        &[0x8a00_0002, 0x0300_0000, 0x9000_0129],
    ));
    words.push(common::header(0x04, 1, 3, true));
    words.push(297);
    words.extend(common::command(0x02, 0, &[0x8100_0004, 0, 0]));
    words.extend(common::command(0x70, 0, &[0x61a8_0029, 30]));
    words.extend(common::command(0x71, 0, &[]));
    words.extend(common::command(0x00, 0, &[]));
    assert!(matches!(
        scan(&common::evd(&words), &clear_flags())?,
        EntryBgmScan::Ready(_)
    ));
    Ok(())
}

#[test]
fn conditional_skip_and_competing_controls_are_not_guessed() -> io::Result<()> {
    let mut unknown = vec![0, 0];
    // Base 2 reads event value 7, which map-entry source context does not own.
    unknown.extend(common::command(0x02, 0, &[0x0200_0004, 7, 0]));
    unknown.extend(common::command(0x70, 0, &[0x61a8_0029, 30]));
    unknown.extend(common::command(0x71, 0, &[]));
    unknown.extend(common::command(0x00, 0, &[]));
    assert!(matches!(
        scan(&common::evd(&unknown), &clear_flags())?,
        EntryBgmScan::Ambiguous(_)
    ));

    for payload in [
        field_setup(&[
            (0x70, 0, vec![0x61a8_0029, 30]),
            (0x70, 0, vec![0x61a8_002a, 30]),
            (0x71, 0, vec![]),
        ]),
        field_setup(&[(0x70, 0, vec![0x61a8_0029, 30]), (0x72, 0, vec![15])]),
        field_setup(&[(0x70, 0, vec![0x61a8_0029, 30]), (0x71, 1, vec![])]),
    ] {
        assert!(matches!(
            scan(&payload, &clear_flags())?,
            EntryBgmScan::Ambiguous(_)
        ));
    }
    Ok(())
}

#[test]
fn the_first_source_pair_is_valid_without_a_special_guard_shape() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(common::command(0x70, 0, &[0x61a8_0029, 30]));
    words.extend(common::command(0x71, 0, &[]));
    words.extend(common::command(0x00, 0, &[]));
    assert!(matches!(
        scan(&common::evd(&words), &clear_flags())?,
        EntryBgmScan::Ready(_)
    ));
    Ok(())
}

#[test]
fn malformed_optional_bgm_input_is_diagnostic_not_a_session_error() -> io::Result<()> {
    let mut payload = field_setup(&[(0x70, 0, vec![0x61a8_0029, 30]), (0x71, 0, vec![])]);
    payload.truncate(payload.len().saturating_sub(2));
    assert!(matches!(
        scan(&payload, &clear_flags())?,
        EntryBgmScan::Absent | EntryBgmScan::Ambiguous(_)
    ));
    Ok(())
}

#[derive(Clone)]
struct Assets {
    row: TriggerMapEntry,
    map_script: Arc<[u8]>,
}

impl EventAssets for Assets {
    // This fixture's map catalog contains only its entry row and script.
    common::background::empty_controller_fixture!();
    fn trigger_map_entry(
        &mut self,
        _file: i32,
        _script: u32,
    ) -> io::Result<Option<TriggerMapEntry>> {
        Ok(Some(self.row.clone()))
    }

    fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((map == 393 && script == 0).then(|| Arc::clone(&self.map_script)))
    }
}

fn row() -> TriggerMapEntry {
    TriggerMapEntry {
        map: Some(393),
        candidates: vec![393],
        kinds: vec![TriggerKind::Contact],
        triggers: "393:100:42".to_owned(),
        origins: vec![TriggerMapOrigin {
            map: 393,
            kinds: vec![TriggerKind::Contact],
            triggers: "393:100:42".to_owned(),
            ..TriggerMapOrigin::default()
        }],
        ..TriggerMapEntry::default()
    }
}

fn session(event: Vec<u8>) -> io::Result<PlaybackSession> {
    let mut prepared = common::prepared(event);
    prepared.entry.file = 660;
    prepared.entry.script = 3;
    let mut options = common::session_options();
    options.policy = PlaybackPolicy::default();
    PlaybackSession::start(
        prepared,
        Box::new(Assets {
            row: row(),
            map_script: Arc::from(music_41_setup()),
        }),
        options,
    )
}

fn endless_event() -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(common::command(0x02, 0, &[0x00ff_fffe]));
    common::evd(&words)
}

#[test]
fn inherited_pair_is_tick_zero_state_and_the_first_publication_prefix() -> io::Result<()> {
    let mut session = session(endless_event())?;
    assert_eq!(session.world().audio.bgm_playing_bank, Some(0));
    let initial = session
        .checkpoints()
        .initial()
        .ok_or_else(|| io::Error::other("initial checkpoint missing"))?;
    assert_eq!(initial.world.audio_requests.len(), 2);
    session.advance(1)?;
    let snapshot = session
        .history()
        .peek(Tick(1))
        .ok_or_else(|| io::Error::other("tick one publication missing"))?;
    assert_eq!(snapshot.audio.requests.len(), 2);
    assert!(matches!(
        snapshot.audio.requests[0].kind,
        AudioRequestKind::BgmSet { music: 41, .. }
    ));
    assert!(matches!(
        snapshot.audio.requests[1].kind,
        AudioRequestKind::BgmPlay { bank: 0 }
    ));
    Ok(())
}

#[test]
fn an_explicit_event_stop_stays_after_the_inherited_pair() -> io::Result<()> {
    let mut event = vec![0, 0];
    event.extend(common::command(0x72, 0, &[15]));
    event.extend(common::command(0x00, 0, &[]));
    let mut session = session(common::evd(&event))?;
    session.advance(1)?;
    let snapshot = session
        .history()
        .peek(Tick(1))
        .ok_or_else(|| io::Error::other("tick one publication missing"))?;
    assert_eq!(snapshot.audio.requests.len(), 3);
    assert!(matches!(
        snapshot.audio.requests[2].kind,
        AudioRequestKind::BgmStop { bank: 0, fade: 15 }
    ));
    assert_eq!(snapshot.audio.state.bgm_playing_bank, None);
    Ok(())
}

#[test]
fn seek_zero_before_first_run_keeps_one_normal_publication() -> io::Result<()> {
    let mut session = session(endless_event())?;
    session.seek(Tick(0), |_| false)?;
    assert_eq!(
        session
            .history()
            .peek(Tick(0))
            .ok_or_else(|| io::Error::other("tick zero publication missing"))?
            .audio
            .requests
            .len(),
        2
    );
    session.advance(1)?;
    let first = session
        .history()
        .peek(Tick(1))
        .ok_or_else(|| io::Error::other("tick one publication missing"))?;
    assert_eq!(first.audio.requests.len(), 2);
    let digest = first.digest().to_owned();
    // Simulation republishes the same Run 1 after every seek. Host audio
    // deduplication belongs to the service journal, not the snapshot.
    session.seek(Tick(0), |_| false)?;
    session.advance(1)?;
    let replayed = session
        .history()
        .peek(Tick(1))
        .ok_or_else(|| io::Error::other("replayed tick one publication missing"))?;
    assert_eq!(replayed.audio.requests.len(), 2);
    assert_eq!(replayed.digest(), digest);
    Ok(())
}
