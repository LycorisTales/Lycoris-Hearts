use crate::common;
use common::command;
use common::evd;

use lycoris_core::DiagnosticEvent;
use lycoris_engine::{
    session::{PlaybackSession, SessionState},
    world::{EventAssets, PlaybackPolicy},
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
