use lycoris_core::GameBuild;
use lycoris_engine::{
    commands::request::{EngineRequest, RequestOrigin},
    game_state::{CONFIG_BYTES, ConfigState, ITEM_PARAMETER_BYTES, SessionSeed},
    interpreter::ScriptHost,
    message::{
        WindowInput,
        event_party::{Action, Phase},
        window_camp::{CAMP_RESULT_DONE, CampPafDuration, CampStyleWindow},
    },
    world::{NoAssets, PlaybackPolicy, World, WorldHost, party::PartyMutation},
};
use std::{io, sync::Arc};
fn config(words: [u32; 5]) -> ConfigState {
    let mut bytes = vec![0; CONFIG_BYTES];
    for (i, word) in words.into_iter().enumerate() {
        bytes[0x834 + i * 4..0x838 + i * 4].copy_from_slice(&word.to_le_bytes());
    }
    ConfigState::from_bytes(&bytes).unwrap()
}
fn world() -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "P05 authored native fixture".into(),
        Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )
    .unwrap();
    world.install_session_seed(seed.ready().unwrap().clone());
    world
}
fn command(world: &mut World, mode: u8, id: u32) -> io::Result<()> {
    WorldHost {
        world,
        assets: &mut NoAssets,
    }
    .request(EngineRequest::from_family(
        RequestOrigin {
            slot: 0,
            script: 1,
            tick: 0,
            mode: 0,
        },
        crate::common::decoded_command(0x18, mode, &[id]),
    ))
}
fn window(party: [u16; 5], flags: [bool; 3], id: u16) -> CampStyleWindow {
    let mut window = CampStyleWindow::for_window(20);
    window.set_party_protection([false, true, false, false]);
    window.set_session(&party, 0);
    window.set_party_roster(&[], 1);
    for variant in [
        0,
        1,
        2,
        3,
        usize::from(lycoris_engine::message::camp_windows::PARTY_LIST_VARIANT),
    ] {
        window.paf_durations[variant] = Some(CampPafDuration { entry: 9, exit: 9 });
    }
    window.paf_durations
        [usize::from(lycoris_engine::message::camp_windows::PARTY_SELECT_CONFIRM_VARIANT)] =
        Some(CampPafDuration {
            entry: 11,
            exit: 11,
        });
    window.character = id;
    window.chr_flags = flags;
    window.run_input(1.0, None, &mut vec![]);
    window.run_input(1.0, None, &mut vec![]);
    window.send(11);
    window
}
fn press(window: &mut CampStyleWindow, input: WindowInput) {
    window.run_input(1.0, Some(input), &mut vec![]);
}
fn advance(window: &mut CampStyleWindow, frames: usize) {
    for _ in 0..frames {
        window.run_input(1.0, None, &mut vec![]);
    }
}
#[test]
fn native_five_word_flags_refusals_and_noop_sort() {
    let mut cfg = config([0xA5010001, 0xEE030000, 0xCC020003, 0, 0]);
    assert_eq!(cfg.add_party(2, false), 1);
    assert_eq!(cfg.party_words()[1], 0xEE010002);
    assert_eq!(cfg.add_party(2, true), -2);
    assert_eq!(cfg.add_party(305, false), -1);
    assert_eq!(cfg.release_party(3, true, false), -3);
    cfg.set_current_character(3);
    assert_eq!(cfg.release_party(3, true, true), 0);
    assert_eq!(cfg.current_character(), 3);
    assert_eq!(cfg.add_party(4, true), 2);
    assert_eq!(cfg.add_party(5, false), 3);
    assert_eq!(cfg.add_party(6, false), 4);
    assert_eq!(cfg.add_party(7, false), -3);
    assert_eq!(cfg.release_party(2, true, false), 0);
    assert_eq!(cfg.party(), [1, 4, 5, 6, 0]);
    assert_eq!(cfg.party_words()[1], 0x00020004);
    assert_eq!(cfg.release_party(4, false, true), 0);
    assert_eq!(cfg.party(), [1, 0, 5, 6, 0]);
}
#[test]
fn release_all_keeps_holes_empty_flags_and_current() {
    let mut cfg = config([0x10001, 0x20002, 0x70000, 0xA0003, 0x30004]);
    cfg.set_current_character(3);
    cfg.release_all_party(true);
    assert_eq!(cfg.party_words(), [0, 0, 0x70000, 0xA0003, 0]);
    cfg.release_all_party(false);
    assert_eq!(cfg.party_words(), [0, 0, 0x70000, 0, 0]);
}
#[test]
fn command_modes_preserve_flags_and_resolve_current_immediately() -> io::Result<()> {
    let mut w = world();
    command(&mut w, 0x81, 1)?;
    command(&mut w, 1, 2)?;
    command(&mut w, 0, 1)?;
    assert_eq!(
        w.session_seed.as_ref().unwrap().state.config.party(),
        [1, 2, 0, 0, 0]
    );
    command(&mut w, 0x80, 1)?;
    command(&mut w, 2, 2)?;
    assert_eq!(w.policy.current_character, 2);
    command(&mut w, 3, 9900)?;
    assert_eq!(
        w.session_seed.as_ref().unwrap().state.config.party_words()[0],
        0x10002
    );
    command(&mut w, 1, 0)?;
    command(&mut w, 1, 305)?;
    let cfg = &mut w.session_seed.as_mut().unwrap().state.config;
    *cfg = config([1, 2, 3, 4, 0x30005]);
    command(&mut w, 3, 5)?;
    assert_eq!(
        w.session_seed.as_ref().unwrap().state.config.party_words()[4],
        0x30005
    );
    Ok(())
}
#[test]
fn missing_effect_owner_refuses_atomically_but_native_refusals_stay_noop() -> io::Result<()> {
    let mut w = world();
    command(&mut w, 1, 1)?;
    w.special_effects = Some(Default::default());
    let before = w.session_seed.as_ref().unwrap().state.config.clone();
    command(&mut w, 1, 1)?;
    assert!(command(&mut w, 1, 2).is_err());
    assert_eq!(w.session_seed.as_ref().unwrap().state.config, before);
    Ok(())
}
#[test]
fn replacement_requires_removable_member_child_yes_and_two_settled_notices() -> io::Result<()> {
    let mut window = window([1, 2, 3, 4, 0], [false; 3], 5);
    assert_eq!(window.event_party.phase, Phase::Select);
    press(&mut window, WindowInput::Confirm);
    assert_eq!(window.event_party.phase, Phase::Select);
    press(&mut window, WindowInput::Cancel);
    assert_eq!(window.event_party.phase, Phase::Select);
    press(&mut window, WindowInput::Down);
    press(&mut window, WindowInput::Confirm);
    assert_eq!(window.event_party.phase, Phase::Select);
    press(&mut window, WindowInput::Down);
    press(&mut window, WindowInput::Confirm);
    assert_eq!(window.event_party.phase, Phase::Confirm);
    let saved = window;
    press(&mut window, WindowInput::Cancel);
    assert_eq!(window.event_party.phase, Phase::Confirm);
    advance(&mut window, 10);
    assert_eq!(window.event_party.phase, Phase::Confirm);
    advance(&mut window, 1);
    assert_eq!(window.event_party.phase, Phase::Select);
    window = saved;
    press(&mut window, WindowInput::Down);
    press(&mut window, WindowInput::Confirm);
    advance(&mut window, 11);
    assert_eq!(window.event_party.phase, Phase::Select);
    window = saved;
    press(&mut window, WindowInput::Confirm);
    assert_eq!(window.event_party.phase, Phase::Confirm);
    advance(&mut window, 11);
    assert_eq!(window.event_party.phase, Phase::Out);
    press(&mut window, WindowInput::Confirm);
    assert_eq!(
        window.event_party.phase,
        Phase::Out,
        "Cross cannot bypass entry animation"
    );
    advance(&mut window, 9);
    assert_eq!(
        window.event_party.phase,
        Phase::Out,
        "settling alone cannot acknowledge notice"
    );
    press(&mut window, WindowInput::Confirm);
    assert_eq!(window.event_party.phase, Phase::In);
    assert_eq!(window.event_party.settled, None);
    press(&mut window, WindowInput::Confirm);
    assert_eq!(window.event_party.phase, Phase::In);
    advance(&mut window, 9);
    press(&mut window, WindowInput::Confirm);
    assert_eq!(window.event_party.phase, Phase::Pending);
    assert_ne!(window.result, CAMP_RESULT_DONE);
    let mut w = world();
    w.session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([1, 2, 3, 4, 0]);
    w.apply_event_party(window.event_party.pending.unwrap())?;
    window.resolve_event_party();
    window.resolve_event_party();
    assert_eq!(
        w.session_seed.as_ref().unwrap().state.config.party(),
        [1, 2, 4, 5, 0]
    );
    assert_ne!(window.result, CAMP_RESULT_DONE);
    window.run_input(1.0, None, &mut vec![]);
    assert_eq!(window.result, CAMP_RESULT_DONE);
    Ok(())
}
#[test]
fn breakup_force_and_protection_follow_native_helpers() -> io::Result<()> {
    for force in [false, true] {
        let mut w = world();
        w.session_seed.as_mut().unwrap().state.config = config([1, 0x20002, 3, 4, 0]);
        w.apply_party_mutation(PartyMutation::Current(3))?;
        w.apply_event_party(Action::Breakup { force })?;
        assert_eq!(
            w.session_seed.as_ref().unwrap().state.config.party(),
            if force {
                [0, 0, 3, 0, 0]
            } else {
                [2, 3, 0, 0, 0]
            }
        );
    }
    Ok(())
}
#[test]
fn checkpoint_restores_persistent_membership_and_current_policy() -> io::Result<()> {
    let mut w = world();
    command(&mut w, 1, 2)?;
    command(&mut w, 2, 2)?;
    let saved = lycoris_engine::checkpoint::WorldState::capture(&w);
    let digest = w.seeded_digest("fixture".into());
    command(&mut w, 1, 3)?;
    command(&mut w, 2, 3)?;
    assert_ne!(w.seeded_digest("fixture".into()), digest);
    saved.restore(&mut w)?;
    assert_eq!(w.policy.current_character, 2);
    assert_eq!(w.seeded_digest("fixture".into()), digest);
    Ok(())
}

#[test]
fn production_window_checkpoint_restores_chooser_and_strict_child_exit_boundary() -> io::Result<()>
{
    use lycoris_engine::message::{WindowParam, window::WindowProcessState};
    let mut w = world();
    w.session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([1, 2, 3, 4, 0]);
    w.session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_current_character(1);
    w.messages
        .windows
        .set_overlay_running(lycoris_engine::message::window::Overlay::Field, true);
    w.messages.windows.send(0, 20, 1, None);
    w.messages.windows.send(
        0,
        20,
        7,
        Some(&WindowParam::EventChrInOut {
            character: 5,
            flags: [false; 3],
        }),
    );
    let mut random = lycoris_engine::rng::EngineRandom::from_seed(1);
    for _ in 0..2 {
        w.run_message(&mut NoAssets, 1.0, &mut random)?;
    }
    w.messages.windows.send(0, 20, 11, None);
    for input in [WindowInput::Down, WindowInput::Confirm] {
        w.run_input = Some(input);
        w.run_message(&mut NoAssets, 1.0, &mut random)?;
    }
    let state = |w: &World| match &w.messages.windows.get(20).unwrap().state {
        WindowProcessState::CampStyle(window) => window.event_party.phase,
        _ => panic!(),
    };
    assert_eq!(state(&w), Phase::Confirm);
    let saved = lycoris_engine::checkpoint::WorldState::capture(&w);
    let digest = w.seeded_digest("chooser".into());
    w.run_input = Some(WindowInput::Cancel);
    w.run_message(&mut NoAssets, 1.0, &mut random)?;
    assert_eq!(state(&w), Phase::Confirm);

    assert_ne!(w.seeded_digest("chooser".into()), digest);
    saved.restore(&mut w)?;
    assert_eq!(state(&w), Phase::Confirm);
    assert_eq!(w.seeded_digest("chooser".into()), digest);
    w.run_input = Some(WindowInput::Confirm);
    w.run_message(&mut NoAssets, 1.0, &mut random)?;
    assert_eq!(state(&w), Phase::Confirm);

    w.run_input = Some(WindowInput::Confirm);
    let error = w
        .run_message(&mut NoAssets, 1.0, &mut random)
        .expect_err("missing native animation receipt");
    let fault = error
        .get_ref()
        .unwrap()
        .downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>()
        .unwrap();
    assert_eq!(fault.finding, "WG08");
    assert_eq!(
        w.session_seed.as_ref().unwrap().state.config.party(),
        [1, 2, 3, 4, 0]
    );
    Ok(())
}

#[test]
fn leave_waits_for_following_in_phase_and_duplicate_aborts_without_mutation() {
    let mut w = window([1, 2, 0, 0, 0], [true, true, false], 2);
    advance(&mut w, 9);
    press(&mut w, WindowInput::Confirm);
    assert_eq!(w.event_party.phase, Phase::In);
    assert!(w.card.is_some(), "the departure notice still needs to exit");
    assert_eq!(w.variant, 1);
    assert!(w.event_party.pending.is_none());
    w.run_input(1.0, None, &mut vec![]);
    assert_eq!(
        w.event_party.pending,
        Some(Action::InOut {
            incoming: 0,
            outgoing: 2,
            force: true
        })
    );
    let mut duplicate = window([1, 2, 0, 0, 0], [false; 3], 2);
    assert_eq!(duplicate.event_party.phase, Phase::End);
    assert_ne!(duplicate.result, CAMP_RESULT_DONE);
    duplicate.run_input(1.0, None, &mut vec![]);
    assert_eq!(duplicate.result, CAMP_RESULT_DONE);
    assert!(duplicate.event_party.pending.is_none());
}

#[test]
fn authored_opcode18_routes_through_interpreter_and_rolls_back_a_failed_run() -> io::Result<()> {
    use crate::common::{evd, header, prepared_usa, session_options};
    use lycoris_engine::session::PlaybackSession;
    let mut words = vec![
        0,
        0,
        header(0x18, 1, 0x81, false),
        2,
        header(0x18, 1, 2, false),
        2,
    ];
    // Add3 and then an unowned BIOS command in one Run: neither may commit.
    words.extend([
        header(0x18, 1, 1, true),
        3,
        header(0x14, 3, 0, false),
        0x310,
        7,
        1,
    ]);
    let prepared = prepared_usa(evd(&words));
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        prepared.identity.source_revision.clone(),
        Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    let mut session =
        PlaybackSession::start_seeded(prepared, Box::new(NoAssets), session_options(), &seed)?;
    session.run()?;
    session.run()?;
    assert_eq!(
        session
            .world()
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .party_words()[0],
        0x20002
    );
    assert_eq!(session.world().policy.current_character, 2);
    let tick = session.tick();
    let before = session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .config
        .clone();
    assert!(session.run().is_err());
    assert_eq!(session.tick(), tick);
    assert_eq!(
        session.world().session_seed.as_ref().unwrap().state.config,
        before
    );
    Ok(())
}
