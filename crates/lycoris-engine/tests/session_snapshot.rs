//! Emulator-style snapshots: a session saved at one tick and installed on a
//! freshly started session continues exactly like uninterrupted play, and a
//! host rewinds by installing a snapshot and replaying the inputs recorded
//! after it (what LycorisViewer does; the game keeps no history).
use crate::common;
use common::{command, evd, selector};
use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    bgm_control::QualifiedBgmInit,
    bgm_service::{BgmDispatch, BgmService, BgmServicePort},
    message::WindowInput,
    pad::{DOWN, LEFT, Ps2PadState, RIGHT, UP},
    session::{PlaybackSession, ReplayTranscript, RunOutcome, SessionSnapshotExport},
    world::{EventAssets, PlaybackPolicy},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex},
};

use common::CODEC;

fn create(id: u16, variant: u8, modelling: u32) -> Vec<u32> {
    command(0x20, 0x01, &[selector(id, variant), 0x0000_0001, modelling])
}

fn set_position(id: u16, variant: u8, position: [f32; 3]) -> Vec<u32> {
    command(
        0x30,
        0x01 | (4 << 5),
        &[
            selector(id, variant),
            0,
            position[0].to_bits(),
            position[1].to_bits(),
            position[2].to_bits(),
        ],
    )
}

/// Two actors, one moving and one toggling visibility, one command per Run.
fn moving_script() -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(create(2, 0, 0x0000_0001));
    words.extend(create(10, 0, 0x0000_0001));
    for step in 0..250u32 {
        let x = step as f32 * 3.0;
        words.extend(set_position(2, 0, [x, 0.0, -x]));
        if step % 3 == 0 {
            let hide = if step % 6 == 0 { 0x80 } else { 0x00 };
            words.extend(command(0x22, 0x01 | hide, &[selector(10, 0)]));
        }
    }
    words.extend(command(0x00, 0, &[]));
    evd(&words)
}

fn moving_session(build: GameBuild) -> io::Result<PlaybackSession> {
    common::session_with(
        moving_script(),
        common::FactsAssets::default(),
        build,
        PlaybackPolicy::default(),
    )
}

fn held(buttons: u16) -> Ps2PadState {
    Ps2PadState {
        connected: true,
        held: buttons,
        pressed: buttons,
        ..Ps2PadState::default()
    }
}

/// Host inputs every timeline receives before the same Run.
fn feed(session: &mut PlaybackSession, tick: u64) {
    match tick {
        3 => session.set_pad_state(held(RIGHT)),
        8 => session.set_wide_display(true),
        12 => session.push_window_input(WindowInput::Down),
        150 => session.set_pad_state(held(DOWN)),
        _ => {}
    }
}

#[test]
fn installed_snapshot_continues_exactly_like_uninterrupted_play() -> io::Result<()> {
    const SAVED: u64 = 130;
    const END: u64 = 230;
    let mut straight = moving_session(GameBuild::Debug)?;
    assert!(straight.set_config_event_flag(8000, true));
    let mut expected = vec![String::new()];
    for tick in 1..=END {
        feed(&mut straight, tick);
        expected.push(straight.run()?.digest);
    }

    let mut original = moving_session(GameBuild::Debug)?;
    assert!(original.set_config_event_flag(8000, true));
    for tick in 1..=SAVED {
        feed(&mut original, tick);
        original.run()?;
    }
    let saved = original.export_snapshot(CODEC)?;
    original.resume_bgm_after_export()?;
    assert_eq!(saved.tick, SAVED);
    assert_eq!(saved.digest, expected[SAVED as usize]);

    let mut ran = moving_session(GameBuild::Debug)?;
    ran.run()?;
    assert_eq!(
        ran.install_snapshot(&saved.bytes, CODEC)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    let mut other_build = moving_session(GameBuild::Usa)?;
    assert_eq!(
        other_build
            .install_snapshot(&saved.bytes, CODEC)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );

    let mut restored = moving_session(GameBuild::Debug)?;
    let installed = restored.install_snapshot(&saved.bytes, CODEC)?;
    assert_eq!(installed.tick, SAVED);
    assert_eq!(installed.digest, saved.digest);
    assert_eq!(restored.tick(), Tick(SAVED));
    assert_eq!(restored.generation(), original.generation());
    assert!(restored.interpreter().flags.get(8000));
    assert!(restored.history().is_empty());

    let picture = restored.publish_restored_picture()?;
    assert_eq!(picture.target, Tick(SAVED));
    assert_eq!(picture.digest, saved.digest);
    assert_eq!(restored.history().newest_tick(), Some(Tick(SAVED)));
    // Publishing the picture changes nothing the next Run reads.
    assert_eq!(restored.resolved_digest(), saved.digest);

    for tick in SAVED + 1..=END {
        feed(&mut restored, tick);
        feed(&mut original, tick);
        let digest = restored.run()?.digest;
        assert_eq!(digest, expected[tick as usize], "restored tick {tick}");
        assert_eq!(
            original.run()?.digest,
            digest,
            "saving changed the original at tick {tick}"
        );
        if tick == SAVED + 1 {
            // The pad held before the save is still held after the load.
            assert_eq!(restored.world().pad.held & RIGHT, RIGHT);
        }
    }
    assert_eq!(restored.world().pad.held & DOWN, DOWN);
    Ok(())
}

const MAP_A: u32 = 504;
const MAP_B: u32 = 507;

struct MapScripts {
    scripts: BTreeMap<u32, Arc<[u8]>>,
    prepared: Arc<Mutex<BTreeSet<u32>>>,
}

impl EventAssets for MapScripts {
    common::background::empty_controller_fixture!();
    // This authored source contains map scripts only; no packing archive exists.
    fn packing_file_size(&mut self, _file: u16) -> io::Result<Option<u64>> {
        Ok(Some(0))
    }
    fn prepare_map_load(&mut self, map: u32) -> io::Result<bool> {
        self.prepared
            .lock()
            .map_err(|_| io::Error::other("prepared-map test lock poisoned"))?
            .insert(map);
        Ok(true)
    }
    fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((script == 0)
            .then(|| self.scripts.get(&map).cloned())
            .flatten())
    }
}

fn name_words(name: &[u8]) -> [u32; 4] {
    let mut bytes = [0u8; 16];
    let length = name.len().min(bytes.len().saturating_sub(1));
    bytes[..length].copy_from_slice(&name[..length]);
    std::array::from_fn(|index| {
        let at = index * 4;
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    })
}

fn map_script(name: &[u8], landscape_id: u8, colour: [f32; 3]) -> Arc<[u8]> {
    let mut words = vec![0, 0];
    words.extend(common::command(0x47, 0x43, &name_words(name)));
    words.extend(common::command(0x48, 0x81, &[u32::from(landscape_id)]));
    words.extend(common::command(
        0x4d,
        0,
        &[
            0x02,
            0,
            colour[0].to_bits(),
            colour[1].to_bits(),
            colour[2].to_bits(),
        ],
    ));
    words.extend(common::command(0x00, 0, &[]));
    Arc::from(common::evd(&words))
}

/// Map A, then a staged change to map B, as `checkpoint_map_state` uses.
fn map_session(prepared: Arc<Mutex<BTreeSet<u32>>>) -> io::Result<PlaybackSession> {
    let mut scripts = BTreeMap::new();
    scripts.insert(MAP_A, map_script(b"SNAPSHOT_A", 3, [0.75, 0.5, 0.25]));
    scripts.insert(MAP_B, map_script(b"SNAPSHOT_B", 7, [0.25, 0.5, 0.75]));
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0, &[MAP_A]));
    words.extend(command(0x42, 0x02, &[]));
    for _ in 0..150 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x40, 1, &[MAP_B]));
    words.extend(command(0x44, 0x33, &[]));
    for _ in 0..180 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        ..PlaybackPolicy::default()
    };
    PlaybackSession::start(
        common::prepared(evd(&words)),
        Box::new(MapScripts { scripts, prepared }),
        options,
    )
}

#[test]
fn installed_snapshot_reprepares_restored_maps_on_a_cold_provider() -> io::Result<()> {
    const SAVED: u64 = 250;
    const END: u64 = 320;
    let mut straight = map_session(Arc::default())?;
    let mut expected = vec![String::new()];
    for _ in 1..=END {
        expected.push(straight.run()?.digest);
    }

    let mut original = map_session(Arc::default())?;
    original.advance(SAVED)?;
    assert_eq!(original.world().map.displayed, Some(MAP_B));
    let saved = original.export_snapshot(CODEC)?;
    original.resume_bgm_after_export()?;
    assert_eq!(saved.digest, expected[SAVED as usize]);

    let prepared = Arc::new(Mutex::new(BTreeSet::new()));
    let mut restored = map_session(Arc::clone(&prepared))?;
    prepared
        .lock()
        .map_err(|_| io::Error::other("prepared-map test lock poisoned"))?
        .clear();
    restored.install_snapshot(&saved.bytes, CODEC)?;
    assert_eq!(restored.world().map.displayed, Some(MAP_B));
    assert!(restored.visual_map_dependencies().contains(&MAP_B));
    restored.publish_restored_picture()?;
    assert!(
        prepared
            .lock()
            .map_err(|_| io::Error::other("prepared-map test lock poisoned"))?
            .contains(&MAP_B),
        "the restored resident map must be prepared before its picture"
    );
    for tick in SAVED + 1..=END {
        assert_eq!(
            restored.run()?.digest,
            expected[tick as usize],
            "restored tick {tick}"
        );
    }
    assert_eq!(restored.world().map.displayed, Some(MAP_B));
    Ok(())
}

/// What a rewinding host keeps: the inputs recorded from the start to the
/// first keyframe, then a snapshot at each keyframe and the inputs recorded
/// from it to the next.
struct Rewind {
    first: Option<ReplayTranscript>,
    keyframes: Vec<(SessionSnapshotExport, Option<ReplayTranscript>)>,
}

impl Rewind {
    fn new() -> Self {
        Self {
            first: None,
            keyframes: Vec::new(),
        }
    }

    /// Close the current segment and start a keyframe at the session's tick.
    fn keyframe(&mut self, session: &mut PlaybackSession) -> io::Result<()> {
        let inputs = common::recorded(session)?;
        let saved = common::save(session)?;
        match self.keyframes.last_mut() {
            Some((_, segment)) => *segment = Some(inputs),
            None => self.first = Some(inputs),
        }
        self.keyframes.push((saved, None));
        Ok(())
    }

    /// The digest at `target`: the nearest keyframe at or before it,
    /// installed on `fresh`, then the inputs recorded after it.
    fn digest_at(&self, fresh: PlaybackSession, target: u64) -> io::Result<String> {
        let keyframe = self
            .keyframes
            .iter()
            .rev()
            .find(|(saved, _)| saved.tick <= target);
        let Some((saved, segment)) = keyframe else {
            let first = self
                .first
                .as_ref()
                .ok_or_else(|| io::Error::other("no inputs"))?;
            return Ok(common::replay_to(fresh, first, target)?.1);
        };
        let mut session = common::restore(fresh, saved)?;
        if saved.tick == target {
            return Ok(session.publish_restored_picture()?.digest);
        }
        let segment = segment
            .as_ref()
            .ok_or_else(|| io::Error::other("the target is past the recording"))?;
        session.install_replay_transcript(segment.until(target)?)?;
        let mut digest = String::new();
        while session.replay_transcript_target().is_some() {
            digest = session.replay_transcript_step()?.digest;
        }
        Ok(digest)
    }
}

#[test]
fn keyframes_and_the_inputs_recorded_after_them_rewind_exactly() -> io::Result<()> {
    const KEY: u64 = 40;
    const RUNS: u64 = 200;
    let mut session = moving_session(GameBuild::Debug)?;
    session.record_inputs(true);
    let mut rewind = Rewind::new();
    let mut expected = vec![String::new()];
    for tick in 1..=RUNS {
        if tick % 7 == 0 {
            session.set_pad_state(held(if tick % 14 == 0 { UP } else { LEFT }));
        }
        expected.push(session.run()?.digest);
        if tick % KEY == 0 && tick < RUNS {
            rewind.keyframe(&mut session)?;
        }
    }
    let (_, last) = rewind
        .keyframes
        .last_mut()
        .ok_or_else(|| io::Error::other("no keyframe"))?;
    *last = Some(common::recorded(&mut session)?);
    for target in [5, 40, 41, 77, 120, 159, 200] {
        assert_eq!(
            rewind.digest_at(moving_session(GameBuild::Debug)?, target)?,
            expected[target as usize],
            "rewind to {target}"
        );
    }
    Ok(())
}

struct BgmAssets(Arc<BgmService>);
impl EventAssets for BgmAssets {
    fn bgm_service_port(&mut self) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        Ok(Some(self.0.clone()))
    }
}

fn bgm_session() -> io::Result<PlaybackSession> {
    let owner = Arc::new(BgmService::new(QualifiedBgmInit::usa_small_ring(false))?);
    let mut words = vec![0, 0];
    for _ in 0..60 {
        words.extend(command(0x0f, 0, &[]));
    }
    PlaybackSession::start(
        common::prepared_for(evd(&words), GameBuild::Usa),
        Box::new(BgmAssets(owner)),
        common::session_options(),
    )
}

fn serial(outcome: &RunOutcome) -> u64 {
    match &outcome.audio.bgm_dispatch {
        BgmDispatch::NativeCommitted(batch) => batch.service_serial,
        other => panic!("native fixture published {other:?}"),
    }
}

#[test]
fn installed_snapshot_restores_music_at_the_saved_held_cut() -> io::Result<()> {
    let mut warm = bgm_session()?;
    for _ in 0..8 {
        warm.run()?;
    }
    let port = warm.bgm_service_port().unwrap();
    port.held_credit(8)?;
    port.held_credit(8)?;
    let saved = warm.export_snapshot(CODEC)?;
    warm.resume_bgm_after_export()?;

    let mut cold = bgm_session()?;
    let installed = cold.install_snapshot(&saved.bytes, CODEC)?;
    assert_eq!(installed.tick, 8);
    assert_eq!(installed.digest, saved.digest);
    assert_eq!(cold.bgm_attachment(), 2);
    assert_eq!(cold.bgm_service_port().unwrap().cut()?.accepted_credit, 10);
    assert_eq!(cold.publish_restored_picture()?.digest, saved.digest);

    for tick in 9..=14u64 {
        let next = warm.run()?;
        let restored = cold.run()?;
        if tick == 9 {
            assert_eq!(serial(&next), 11);
            assert_eq!(serial(&restored), 11);
        }
        assert_eq!(restored.digest, next.digest, "tick {tick}");
    }
    Ok(())
}

#[test]
fn music_rewinds_from_keyframes_with_held_credits_between_them() -> io::Result<()> {
    let mut session = bgm_session()?;
    session.record_inputs(true);
    let port = session.bgm_service_port().unwrap();
    let mut rewind = Rewind::new();
    let mut digests = vec![String::new()];
    for tick in 1..=40u64 {
        digests.push(session.run()?.digest);
        if tick == 20 || tick == 27 {
            port.held_credit(tick)?;
            port.held_credit(tick)?;
        }
        if tick % 16 == 0 {
            rewind.keyframe(&mut session)?;
        }
    }
    let (_, last) = rewind
        .keyframes
        .last_mut()
        .ok_or_else(|| io::Error::other("no keyframe"))?;
    *last = Some(common::recorded(&mut session)?);
    for target in [35u64, 32, 40, 20, 21, 27, 28, 9] {
        assert_eq!(
            rewind.digest_at(bgm_session()?, target)?,
            digests[target as usize],
            "rewind to {target}"
        );
    }
    Ok(())
}

#[test]
fn active_skip_survives_snapshot_install() -> io::Result<()> {
    let mut source = moving_session(GameBuild::Debug)?;
    source.run()?;
    source.set_event_skip(true);
    let saved = source.export_snapshot(CODEC)?;
    source.resume_bgm_after_export()?;
    let mut restored = moving_session(GameBuild::Debug)?;
    restored.install_snapshot(&saved.bytes, CODEC)?;
    assert!(restored.event_skip());
    assert_eq!(source.run()?.digest, restored.run()?.digest);
    Ok(())
}
