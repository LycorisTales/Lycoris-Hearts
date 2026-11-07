use crate::common;
use common::command;
use common::evd;

use lycoris_core::DiagnosticEvent;
use lycoris_engine::{
    movement::GroundHit,
    session::PlaybackSession,
    trigger_entry::{
        EntrySource, StandPose, StandSource, TriggerKind, TriggerMapEntry, TriggerMapOrigin,
    },
    world::{EventAssets, PlaybackPolicy, map_change},
};
use std::{io, sync::Arc};

/// A script that never ends, so the session keeps running while the entry is
/// inspected. `conditional_relative_jump` with a zero condition kind and a
/// `-2` word displacement is an unconditional branch onto itself.
fn spinning_script() -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x02, 0, &[0x00ff_fffe]));
    evd(&words)
}

/// Map script 0 launches the prepared fixture's event 419/1 and immediately
/// ends, the source shape proven for map 393 -> 660/2.
fn terminal_init_script() -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x06, 0, &[419]));
    words.extend(command(0x04, 1, &[1]));
    words.extend(command(0x00, 0, &[]));
    evd(&words)
}

/// With gate true this is the terminal 419/1 launcher. Before that story flag
/// is raised, the same map init reaches its ordinary field setup and hides the
/// phonobox particle node. The relative jump is based at offset 24 and lands
/// on the visibility command at offset 44.
fn terminal_init_with_field_visibility(gate: u32) -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x02, 0, &[0x8100_0005, gate, 1]));
    words.extend(command(0x06, 0, &[419]));
    words.extend(command(0x04, 1, &[1]));
    words.extend(command(0x00, 0, &[]));
    words.extend(command(
        0x47,
        0x41,
        &[u32::from_le_bytes(*b"EVA_"), u32::from_le_bytes(*b"NOTE")],
    ));
    words.extend(command(0x00, 0, &[]));
    evd(&words)
}

/// The provider a trigger-map entry needs: the row, the map's own script, one
/// stand record and a ground height under it.
#[derive(Default, Clone)]
struct TriggerAssets {
    row: Option<TriggerMapEntry>,
    map_script: Option<Arc<[u8]>>,
    stand: Option<StandPose>,
    ground: Option<f32>,
}

impl EventAssets for TriggerAssets {
    // Stand/ground/script facts are the complete synthetic map catalog.
    common::background::empty_controller_fixture!();
    fn map_script(&mut self, _map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((script == 0).then(|| self.map_script.clone()).flatten())
    }

    fn trigger_map_entry(
        &mut self,
        _file: i32,
        _script: u32,
    ) -> io::Result<Option<TriggerMapEntry>> {
        Ok(self.row.clone())
    }

    fn map_stand_position(&mut self, _map: u32, _index: u32) -> io::Result<Option<StandPose>> {
        Ok(self.stand)
    }

    fn ground_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
    ) -> io::Result<Option<GroundHit>> {
        Ok(self.ground.map(|height| GroundHit {
            height,
            accepted: true,
            payload: 0,
            group: 0,
            land_event: 0,
            camera_payload: 0,
        }))
    }
}

fn row(map: Option<u32>) -> TriggerMapEntry {
    let candidates = map.map_or_else(|| vec![130, 131, 210], |value| vec![value]);
    TriggerMapEntry {
        entry_source: EntrySource::MapTrigger,
        map,
        origins: candidates
            .iter()
            .map(|candidate| TriggerMapOrigin {
                map: *candidate,
                kinds: vec![TriggerKind::Contact],
                selected_trigger: format!("{candidate}:100:30"),
                triggers: format!("{candidate}:100:30"),
                stand: 7,
                stand_source: StandSource::RbadEntrance,
                flags_set: vec![276],
                flags_clear: vec![4503],
                alternative_count: 1,
                ..TriggerMapOrigin::default()
            })
            .collect(),
        candidates,
        kinds: vec![TriggerKind::Contact],
        triggers: "170:100:30".to_owned(),
        stand: 7,
        stand_source: StandSource::RbadEntrance,
        clock_ticks: None,
        clock_window: "-".to_owned(),
        flags_set: vec![276],
        flags_clear: vec![4503],
        verdict: "map-triggered".to_owned(),
        own_map: None,
    }
}

fn session_with(assets: TriggerAssets, policy: PlaybackPolicy) -> io::Result<PlaybackSession> {
    session_with_payload(assets, policy, spinning_script())
}

fn session_with_payload(
    assets: TriggerAssets,
    policy: PlaybackPolicy,
    payload: Vec<u8>,
) -> io::Result<PlaybackSession> {
    let prepared = {
        let mut event = common::prepared(payload);
        event.entry.file = 419;
        event
    };
    let mut options = common::session_options();
    options.policy = policy;
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    // Tests replay the recording on a fresh session to check entry state.
    session.record_inputs(true);
    Ok(session)
}

fn reported(diagnostics: &[DiagnosticEvent], code: &str) -> bool {
    diagnostics.iter().any(|event| event.code == code)
}

// ---------------------------------------------------------------------------

#[test]
fn only_an_init_trigger_inherits_step3s_held_black_fade() -> io::Result<()> {
    let mut init = row(Some(170));
    init.kinds = vec![TriggerKind::Init];
    init.origins[0].kinds = vec![TriggerKind::Init];

    // Preset 0 is black -> clear over 60 Runs. It must replace, rather than
    // compose with, the field-mode entry's completed black fade.
    let mut event_words = vec![0, 0];
    event_words.extend(command(0x67, 0, &[60, 0]));
    event_words.extend(command(0x02, 0, &[0x00ff_fffe]));
    let assets = TriggerAssets {
        row: Some(init),
        map_script: Some(Arc::from(terminal_init_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let start =
        || session_with_payload(assets.clone(), PlaybackPolicy::default(), evd(&event_words));
    let mut session = start()?;
    let inherited = session
        .world()
        .fade
        .get(0)
        .ok_or_else(|| io::Error::other("init entry did not install fade slot 0"))?;
    assert_eq!(inherited.target_color(), map_change::CHANGE_FADE_END);
    assert_eq!(inherited.working(), 3, "the pre-event fade is held");
    let initial = lycoris_engine::checkpoint::WorldState::capture(session.world());
    assert!(
        initial.pending_script_starts.is_empty(),
        "script 0 already launched the init-trigger event and ended before this boundary"
    );
    assert_eq!(
        initial.fade[0]
            .as_ref()
            .map(lycoris_engine::fade::ColorFade::target_color),
        Some(map_change::CHANGE_FADE_END)
    );

    session.advance(1)?;
    assert_eq!(
        session
            .history()
            .peek(lycoris_core::Tick(1))
            .and_then(|snapshot| snapshot.fade[0]),
        Some([map_change::CHANGE_FADE_END; 4]),
        "Command67's first frame starts from black"
    );
    let authored = session
        .world()
        .fade
        .get(0)
        .ok_or_else(|| io::Error::other("Command67 removed fade slot 0"))?;
    assert_eq!(authored.target_color(), 0, "Command67 replaced the seed");
    assert_eq!(authored.working(), 1);

    let (replayed, _) = common::replay_to(start()?, &common::recorded(&mut session)?, 0)?;
    let restored = replayed
        .world()
        .fade
        .get(0)
        .ok_or_else(|| io::Error::other("a replay to zero did not restore entry fade"))?;
    assert_eq!(restored.target_color(), map_change::CHANGE_FADE_END);
    assert_eq!(restored.working(), 3);

    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let contact = session_with(assets, PlaybackPolicy::default())?;
    assert!(
        contact.world().fade.get(0).is_none(),
        "a contact launch keeps the visible field and its inherited BGM state"
    );
    assert_eq!(
        lycoris_engine::checkpoint::WorldState::capture(contact.world())
            .pending_script_starts
            .len(),
        1,
        "contact entry still starts the live field's map script"
    );
    Ok(())
}

#[test]
fn an_init_events_command_42_starts_one_map_script_after_its_guards() -> io::Result<()> {
    const MAP_FADE_GUARD: u32 = 270;
    const MAP_NAME_GUARD: u32 = 921;
    let mut init = row(Some(393));
    init.kinds = vec![TriggerKind::Init];
    init.origins[0].kinds = vec![TriggerKind::Init];

    let mut event_words = vec![0, 0];
    event_words.extend(command(0x10, 0, &[MAP_FADE_GUARD | (1 << 16)]));
    event_words.extend(command(0x10, 0, &[MAP_NAME_GUARD | (1 << 16)]));
    event_words.extend(command(0x42, 0x03, &[]));
    event_words.extend(command(0x02, 0, &[0x00ff_fffe]));
    let assets = TriggerAssets {
        row: Some(init),
        map_script: Some(Arc::from(terminal_init_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let start =
        || session_with_payload(assets.clone(), PlaybackPolicy::default(), evd(&event_words));
    let mut session = start()?;
    assert_eq!(
        lycoris_engine::checkpoint::WorldState::capture(session.world())
            .pending_script_starts
            .len(),
        0,
        "the already-ended init launcher is absent at tick zero"
    );
    assert!(
        session.world().field_transition_flags.is_empty(),
        "SettingMap's skipped-initializer cleanup precedes the event boundary"
    );
    assert!(!session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(!session.interpreter().flags.get(MAP_NAME_GUARD));
    // The synthetic helper deliberately clears the EVD keep-going bit, so the
    // two flag writes and Command42 occupy one Run each.
    session.advance(1)?;
    assert!(session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(!session.interpreter().flags.get(MAP_NAME_GUARD));
    session.advance(1)?;
    assert!(session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(session.interpreter().flags.get(MAP_NAME_GUARD));
    session.advance(1)?;
    assert!(session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(session.interpreter().flags.get(MAP_NAME_GUARD));
    assert_eq!(
        session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| {
                slot.live()
                    && slot.mode() == map_change::MAP_SCRIPT_MODE
                    && slot.script_number == map_change::MAP_SCRIPT_NUMBER
            })
            .count(),
        1,
        "only the event's authored opcode 0x42 starts map script 0"
    );
    let digest = session.last_digest().to_owned();
    let random = session.interpreter().random.clone();
    let transcript = common::recorded(&mut session)?;
    let (zero, _) = common::replay_to(start()?, &transcript, 0)?;
    assert!(zero.world().field_transition_flags.is_empty());
    assert!(!zero.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(!zero.interpreter().flags.get(MAP_NAME_GUARD));
    let (session, replayed_digest) = common::replay_to(start()?, &transcript, 3)?;
    assert_eq!(replayed_digest, digest);
    assert_eq!(session.interpreter().random, random);
    assert!(session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(session.interpreter().flags.get(MAP_NAME_GUARD));
    assert_eq!(
        session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| {
                slot.live()
                    && slot.mode() == map_change::MAP_SCRIPT_MODE
                    && slot.script_number == map_change::MAP_SCRIPT_NUMBER
            })
            .count(),
        1
    );
    Ok(())
}

/// A terminal init's script-0 start is consumed, but the attached scene keeps
/// the visibility written by the earlier ordinary field entry. Reconstructing
/// that state must not replay script 0 beside the event or consume the live
/// script RNG.
#[test]
fn a_terminal_init_inherits_its_completed_field_visibility() -> io::Result<()> {
    const INIT_GATE: u32 = 276;
    let mut init = row(Some(754));
    init.kinds = vec![TriggerKind::Init];
    init.origins[0].kinds = vec![TriggerKind::Init];
    init.origins[0].flags_set = vec![INIT_GATE];
    init.flags_set = vec![INIT_GATE];
    let assets = TriggerAssets {
        row: Some(init),
        map_script: Some(Arc::from(
            terminal_init_with_field_visibility(INIT_GATE).as_slice(),
        )),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let session = session_with(assets, PlaybackPolicy::default())?;

    assert_eq!(session.world().map.visibility.applied(), 1);
    assert_eq!(
        session.world().map.visibility.resolved(0, b"EVA_NOTE"),
        Some(0.0),
        "the ordinary setup's Command47 hide survives at the event boundary"
    );
    assert!(
        session.world().pending_script_starts.is_empty(),
        "the already-consumed terminal launcher is not queued again"
    );
    assert!(
        !session
            .interpreter()
            .script_running(map_change::MAP_SCRIPT_MODE, map_change::MAP_SCRIPT_NUMBER)
    );

    let cold_policy = PlaybackPolicy {
        preload_trigger_map: false,
        ..PlaybackPolicy::default()
    };
    let cold = session_with(TriggerAssets::default(), cold_policy)?;
    assert_eq!(
        session.interpreter().random,
        cold.interpreter().random,
        "the disposable field setup must not advance the event's RNG"
    );
    Ok(())
}

#[test]
fn a_trigger_row_enters_its_map_settled_before_tick_one() -> io::Result<()> {
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose {
            authored: [-321.0, 12.0, -1558.0],
            rotation: [0.0, 1.5, 0.0],
            empty: false,
        }),
        ground: Some(-4.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;
    assert_eq!(
        session.world().map.displayed,
        Some(170),
        "the map is there before any Run"
    );
    // `World` holds its notes until a Run drains them into the session, so one
    // Run is executed before the diagnostic channel is read.
    session.advance(1)?;
    assert_eq!(session.world().map.displayed, Some(170));
    assert!(
        session.world().map.animation.settled,
        "setting map's 0x1000 bit is what back ground process's whole animation stage is gated on"
    );
    assert!(reported(session.diagnostics(), "session.entry.trigger_map"));

    assert!(
        session
            .interpreter()
            .script_running(map_change::MAP_SCRIPT_MODE, map_change::MAP_SCRIPT_NUMBER)
    );
    Ok(())
}

#[test]
fn a_replay_from_zero_replays_the_preloaded_map_init_script() -> io::Result<()> {
    const MAP_INIT_FLAG: u32 = 777;
    let mut map_words = vec![0, 0];
    map_words.extend(command(0x10, 0, &[MAP_INIT_FLAG | (1 << 16)]));
    map_words.extend(command(0x00, 0, &[]));
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(evd(&map_words))),
        stand: Some(StandPose {
            authored: [-321.0, 12.0, -1558.0],
            rotation: [0.0, 1.5, 0.0],
            empty: false,
        }),
        ground: Some(-4.0),
    };
    let mut session = session_with(assets.clone(), PlaybackPolicy::default())?;
    let initial = lycoris_engine::checkpoint::WorldState::capture(session.world());
    assert_eq!(initial.pending_script_starts.len(), 1);
    assert!(initial.pending_rail_arm);

    let outcomes = session.advance(130)?;
    assert!(session.interpreter().flags.get(MAP_INIT_FLAG));
    let expected = outcomes
        .iter()
        .find(|outcome| outcome.tick.0 == 120)
        .map(|outcome| outcome.digest.clone())
        .ok_or_else(|| io::Error::other("uninterrupted playback missed tick 120"))?;
    let (replayed, digest) = common::replay_to(
        session_with(assets, PlaybackPolicy::default())?,
        &common::recorded(&mut session)?,
        120,
    )?;
    assert_eq!(digest, expected);
    assert!(
        replayed.interpreter().flags.get(MAP_INIT_FLAG),
        "the replayed pre-tick-one start must run map script 0 again"
    );
    assert!(replayed.history().peek(lycoris_core::Tick(120)).is_some());
    Ok(())
}

/// The knob off is the cold start the port had: no map, no settle, no
/// placement, and the provider is not even asked for a stand.
#[test]
fn the_policy_off_restores_the_cold_start() -> io::Result<()> {
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose {
            authored: [1.0, 2.0, 3.0],
            rotation: [0.0; 3],
            empty: false,
        }),
        ground: Some(0.0),
    };
    let policy = PlaybackPolicy {
        preload_trigger_map: false,
        ..PlaybackPolicy::default()
    };
    let mut session = session_with(assets, policy)?;
    assert_eq!(session.world().map.displayed, None);
    assert!(!session.world().map.animation.settled);
    assert!(session.world().entry_stand.is_none());
    session.advance(1)?;
    assert!(!reported(
        session.diagnostics(),
        "session.entry.trigger_map"
    ));
    Ok(())
}

// ---------------------------------------------------------------------------
// A direct source map predates every event-body map command
// ---------------------------------------------------------------------------

/// A direct field origin remains the entry map even when the event body loads
/// another map. The latter can replace it only after the event begins.
#[test]
fn a_script_that_loads_another_map_still_enters_its_source_map() -> io::Result<()> {
    let mut own = row(Some(170));
    own.own_map = Some(6);
    let assets = TriggerAssets {
        row: Some(own),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };

    let mut words = vec![0, 0];
    words.extend(command(0x40, 0, &[6]));
    words.extend(command(0x02, 0, &[0x00ff_fffe]));
    let mut session = session_with_payload(assets, PlaybackPolicy::default(), evd(&words))?;
    assert_eq!(
        session.world().map.displayed,
        Some(170),
        "the field-origin map exists before the event body's first Run"
    );
    assert!(
        session.interpreter().flags.get(276),
        "the direct contact launch gate is part of the source context"
    );
    session.advance(1)?;
    assert_eq!(session.world().map.displayed, Some(6));
    assert!(reported(session.diagnostics(), "session.entry.trigger_map"));
    Ok(())
}
