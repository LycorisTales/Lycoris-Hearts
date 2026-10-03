use crate::common;
use common::command;
use common::evd;

use lycoris_core::DiagnosticEvent;
use lycoris_engine::{
    background::{BackgroundLoad, BackgroundSlot, BackgroundSlots},
    session::{PlaybackSession, SessionState},
    world::{EventAssets, PlaybackPolicy, map_change},
};
use std::{io, sync::Arc};

#[derive(Default)]
struct MapAssets {
    map_script: Option<Arc<[u8]>>,
}

impl EventAssets for MapAssets {
    // The complete synthetic map source is its script; no RBAD/SAF exists.
    common::background::empty_controller_fixture!();
    fn packing_file_size(&mut self, _: u16) -> io::Result<Option<u64>> {
        Ok(Some(0))
    }
    fn map_script(&mut self, _map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok(if script == 0 {
            self.map_script.clone()
        } else {
            None
        })
    }
}

fn session_with(
    payload: Vec<u8>,
    assets: MapAssets,
    policy: PlaybackPolicy,
) -> io::Result<PlaybackSession> {
    common::session_with(payload, assets, lycoris_core::GameBuild::Debug, policy)
}

fn reported(diagnostics: &[DiagnosticEvent], code: &str) -> bool {
    diagnostics.iter().any(|event| event.code == code)
}

fn stage_and_change(map: u32, argument: u8) -> Vec<u32> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x01, &[map]));
    words.extend(command(0x44, argument, &[]));
    words.extend(command(0x00, 0, &[]));
    words
}

// ---------------------------------------------------------------------------
// The transcription itself
// ---------------------------------------------------------------------------

#[test]
fn the_change_map_process_state_table_is_eleven_arms() {
    assert_eq!(
        map_change::STATE_ARMS,
        [
            0x0028_7848,
            0x0028_7078,
            0x0028_7138,
            0x0028_7178,
            0x0028_72B8,
            0x0028_7560,
            0x0028_75B0,
            0x0028_7668,
            0x0028_76C0,
            0x0028_7758,
            0x0028_77F8,
        ]
    );

    assert_eq!(map_change::MAP_SCRIPT_MODE, 3);
    assert_eq!(map_change::MAP_SCRIPT_NUMBER, 0);

    assert!((map_change::CHANGE_FADE_FRAMES - 60.0).abs() < f32::EPSILON);
}

#[test]
fn only_a_started_change_returns_zero() {
    assert_eq!(map_change::ChangeMapResult::Started.engine_result(), 0);
    for refusal in [
        map_change::ChangeMapResult::AlreadyInFlight,
        map_change::ChangeMapResult::SlotOutOfRange,
        map_change::ChangeMapResult::NoStagedMap,
    ] {
        assert_eq!(refusal.engine_result(), -1);
    }
}

#[test]
fn background_slots_swap_exchanges_two_records() {
    let mut slots: BackgroundSlots<u32> =
        BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
            map: index as u16,
            status: index as u16 * 4,
            flags: 0,
            resource: Some(index as u32),
        }));
    slots.swap(0, 2);
    assert_eq!(slots.slots()[0].resource, Some(2));
    assert_eq!(slots.slots()[2].resource, Some(0));
    assert_eq!(slots.slots()[0].map, 2);
    slots.swap(1, 1);
    assert_eq!(slots.slots()[1].resource, Some(1));
    slots.swap(0, 9);
    assert_eq!(slots.slots()[0].resource, Some(2));
}

#[test]
fn command_44_starts_a_change_on_slot_1_at_state_3() -> io::Result<()> {
    let mut session = session_with(
        evd(&stage_and_change(303, 0x33)),
        MapAssets::default(),
        PlaybackPolicy::default(),
    )?;
    session.advance(2)?;
    let transition = session
        .world()
        .map
        .transition
        .ok_or_else(|| io::Error::other("no transition"))?;
    assert_eq!(transition.to_slot, 1);
    assert_eq!(transition.map, 303);
    assert_eq!(transition.flags, 0x33);

    assert_eq!(transition.state, 4);
    Ok(())
}

#[test]
fn argument_bit_2_enters_at_the_fade_state_and_starts_the_fade() -> io::Result<()> {
    let mut session = session_with(
        evd(&stage_and_change(303, 0x37)),
        MapAssets::default(),
        PlaybackPolicy::default(),
    )?;
    session.advance(1)?;
    assert!(
        session.world().map.transition.is_none(),
        "the change has not been asked for yet"
    );
    session.advance(1)?;

    assert_eq!(
        session
            .world()
            .map
            .transition
            .map(|transition| transition.state),
        Some(2)
    );
    let fade = session
        .world()
        .fade
        .get(0)
        .ok_or_else(|| io::Error::other("state 1 started no fade"))?;
    assert_eq!(fade.target_color(), 0x8000_0000);
    assert!(reported(
        session.diagnostics(),
        "session.map.change_stop_se"
    ));
    Ok(())
}

#[test]
fn a_change_on_an_unstaged_slot_is_refused_and_installs_no_wait() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x44, 0x33, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), MapAssets::default(), PlaybackPolicy::default())?;
    session.advance(4)?;
    assert!(session.world().map.transition.is_none());
    assert!(reported(
        session.diagnostics(),
        "session.map.change_refused"
    ));
    // Nothing held the script: it reached `end_script`.
    assert!(matches!(session.state(), SessionState::Completed));
    Ok(())
}

#[test]
fn the_type_9_wait_holds_the_slot_for_the_whole_change() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x01, &[303]));
    words.extend(command(0x44, 0x37, &[]));
    words.extend(command(0x40, 0x01, &[310]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), MapAssets::default(), PlaybackPolicy::default())?;
    session.advance(30)?;

    assert_eq!(
        session
            .world()
            .map
            .transition
            .map(|transition| transition.map),
        Some(303)
    );
    assert!(!matches!(session.state(), SessionState::Completed));
    session.advance(60)?;
    assert!(session.world().map.transition.is_none());
    assert_eq!(session.world().map.displayed, Some(303));
    assert!(matches!(session.state(), SessionState::Completed));
    Ok(())
}

#[test]
fn the_change_lands_the_map_and_releases_the_type_9_wait() -> io::Result<()> {
    let mut session = session_with(
        evd(&stage_and_change(303, 0x33)),
        MapAssets::default(),
        PlaybackPolicy::default(),
    )?;
    session.advance(2)?;
    assert_eq!(session.world().map.displayed, None);
    assert!(
        !matches!(session.state(), SessionState::Completed),
        "the type-9 wait holds"
    );
    session.advance(20)?;
    assert_eq!(session.world().map.displayed, Some(303));
    assert!(session.world().map.transition.is_none());
    assert!(
        matches!(session.state(), SessionState::Completed),
        "the wait releases when the state byte reaches 0"
    );

    assert_eq!(
        session.world().map.slots.slots()[0]
            .resource
            .map(|resource| resource.map),
        Some(303)
    );
    Ok(())
}

#[test]
fn the_landing_starts_the_maps_own_mode_3_script_0() -> io::Result<()> {
    // A map script that runs one nop and ends.
    let map_script = evd(&{
        let mut words = vec![0, 0];
        words.extend(command(0x0f, 0, &[]));
        words.extend(command(0x00, 0, &[]));
        words
    });
    let assets = MapAssets {
        map_script: Some(Arc::from(map_script.as_slice())),
    };
    let mut session = session_with(
        evd(&stage_and_change(303, 0x33)),
        assets,
        PlaybackPolicy::default(),
    )?;
    session.advance(30)?;
    assert_eq!(session.world().map.displayed, Some(303));
    assert!(
        session.world().map.transition.is_none(),
        "state 8 released once the map script ended"
    );
    assert!(reported(
        session.diagnostics(),
        "session.map.setting_map_partial"
    ));
    Ok(())
}

#[test]
fn a_flags_value_without_bit_1_starts_no_map_script() -> io::Result<()> {
    let map_script = evd(&{
        let mut words = vec![0, 0];
        // A map script that never ends: if it were started, state 8 would
        // hold for ever and the map would never land.
        words.extend(command(0x02, 0, &[0x00ff_fffe]));
        words
    });
    let assets = MapAssets {
        map_script: Some(Arc::from(map_script.as_slice())),
    };
    let mut session = session_with(
        evd(&stage_and_change(303, 0x13)),
        assets,
        PlaybackPolicy::default(),
    )?;
    session.advance(30)?;
    assert_eq!(session.world().map.displayed, Some(303));
    assert!(session.world().map.transition.is_none());
    Ok(())
}

#[test]
fn state_8_holds_while_the_map_script_is_still_running() -> io::Result<()> {
    let map_script = evd(&{
        let mut words = vec![0, 0];
        // `conditional_relative_jump` with a zero condition kind and a -2 word
        // displacement: an unconditional branch onto itself.
        words.extend(command(0x02, 0, &[0x00ff_fffe]));
        words
    });
    let assets = MapAssets {
        map_script: Some(Arc::from(map_script.as_slice())),
    };
    let mut session = session_with(
        evd(&stage_and_change(303, 0x33)),
        assets,
        PlaybackPolicy::default(),
    )?;
    session.advance(60)?;
    assert_eq!(session.world().map.displayed, Some(303), "state 7 ran");
    assert_eq!(
        session
            .world()
            .map
            .transition
            .map(|transition| transition.state),
        Some(8),
        "state 8 is still holding on the map script"
    );
    assert!(!matches!(session.state(), SessionState::Completed));
    Ok(())
}

#[test]
fn the_policy_can_switch_the_map_script_off() -> io::Result<()> {
    let map_script = evd(&{
        let mut words = vec![0, 0];
        words.extend(command(0x02, 0, &[0x00ff_fffe]));
        words
    });
    let assets = MapAssets {
        map_script: Some(Arc::from(map_script.as_slice())),
    };
    let policy = PlaybackPolicy {
        change_map_runs_map_script: false,
        ..PlaybackPolicy::default()
    };
    let mut session = session_with(evd(&stage_and_change(303, 0x33)), assets, policy)?;
    session.advance(30)?;
    assert_eq!(session.world().map.displayed, Some(303));
    assert!(session.world().map.transition.is_none());
    assert!(reported(
        session.diagnostics(),
        "session.map.map_script_disabled"
    ));
    Ok(())
}

#[test]
fn command_42_installs_the_type_7_map_script_wait() -> io::Result<()> {
    let map_script = evd(&{
        let mut words = vec![0, 0];
        words.extend(command(0x0f, 0, &[]));
        words.extend(command(0x0f, 0, &[]));
        words.extend(command(0x0f, 0, &[]));
        words.extend(command(0x00, 0, &[]));
        words
    });
    let assets = MapAssets {
        map_script: Some(Arc::from(map_script.as_slice())),
    };
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x00, &[303]));
    words.extend(command(0x42, 0x02, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), assets, PlaybackPolicy::default())?;
    session.advance(2)?;

    assert_eq!(session.world().map.displayed, Some(303));
    assert!(
        !matches!(session.state(), SessionState::Completed),
        "the type-7 wait holds while the map script runs"
    );
    session.advance(10)?;
    assert!(matches!(session.state(), SessionState::Completed));
    Ok(())
}

#[test]
fn command_42_without_bit_1_installs_no_wait() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x00, &[303]));
    words.extend(command(0x42, 0x01, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), MapAssets::default(), PlaybackPolicy::default())?;
    session.advance(4)?;
    assert_eq!(session.world().map.displayed, Some(303));
    assert!(matches!(session.state(), SessionState::Completed));
    Ok(())
}

#[test]
fn command_40_still_only_stages() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x01, &[303]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), MapAssets::default(), PlaybackPolicy::default())?;
    session.advance(3)?;
    assert_eq!(session.world().map.displayed, None);
    assert_eq!(session.world().map.slots.slots()[1].map, 303);
    let load = BackgroundLoad {
        slot: 1,
        map: 303,
        option: false,
    };
    assert_eq!(load.slot, 1);
    Ok(())
}

#[test]
fn a_map_change_restarts_the_map_animation_counter_at_zero() -> io::Result<()> {
    let mut words = vec![0u32, 0];
    words.extend(command(0x45, 0x01, &[0, 500.0f32.to_bits()]));
    words.extend(command(0x40, 0x01, &[303]));
    words.extend(command(0x44, 0x33, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), MapAssets::default(), PlaybackPolicy::default())?;
    session.advance(1)?;
    assert_eq!(session.world().map.animation.frame, 500.0);

    session.advance(20)?;
    assert_eq!(session.world().map.displayed, Some(303));
    assert!(session.world().map.transition.is_none());
    let clock = session.world().map.animation;
    assert!(clock.settled, "SettingMap set [background+0x6] bit 0x1000");
    assert_eq!(clock.speed, 1.0, "SettingMap wrote background+0x724 = 1.0");
    // The counter restarted at zero and has only advanced for the Runs since
    // state 7, which is far fewer than the 500 it held.
    assert!(
        clock.frame < 500.0,
        "DetachData zeroed the counter: {}",
        clock.frame
    );
    assert_eq!(
        clock.evaluated,
        Some(clock.frame - 1.0),
        "SetValues sees the pre-advance counter (0x002879DC before 0x00287A1C)"
    );
    Ok(())
}
