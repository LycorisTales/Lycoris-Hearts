//! Verification-only Debug R2 route recorder for the field-visual GPU witness.
//!
//! The waypoints are the captured-player positions printed by the repository's
//! `p2s.py --camera` for the supplied original Debug Room states. Production
//! code contains none of these coordinates or the steering diagnostic.
use super::playback::{PlayRequest, start_session};
use lycoris_engine::{field_control::camera_base_yaw, game_state::SeedSource, pad::Ps2PadState};
use std::{io, path::PathBuf};

#[derive(Clone, Copy)]
struct Waypoint {
    label: &'static str,
    xz: [f32; 2],
    tolerance: f32,
    settle: usize,
    capture: bool,
}

fn request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        game_path,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: true,
        world_clock_start_ticks: super::playback::DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: None,
        field_entry: Some(SeedSource::DebugR2),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
    })
}

fn run_with_capture_feedback(
    session: &mut lycoris_engine::session::PlaybackSession,
) -> io::Result<()> {
    session.run()?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    Ok(())
}

fn encode_native_axis(component: f32) -> u8 {
    if component.abs() < 0.5 {
        128
    } else {
        (128.0 + component.signum() * (32.0 + component.abs()))
            .round()
            .clamp(0.0, 255.0) as u8
    }
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; records a Debug R2 GPU route"]
fn real_native_debug_r2_records_visual_witness_route() -> io::Result<()> {
    const WAYPOINTS: [Waypoint; 4] = [
        Waypoint {
            label: "healing-and-blackjack",
            xz: [-530.815, 1217.1014],
            tolerance: 10.0,
            settle: 90,
            capture: true,
        },
        Waypoint {
            label: "blackjack-bypass",
            xz: [-300.0, 1400.0],
            tolerance: 20.0,
            settle: 0,
            capture: false,
        },
        Waypoint {
            label: "blackjack-and-save-wide",
            xz: [-489.05798, 1549.6149],
            tolerance: 10.0,
            settle: 90,
            capture: true,
        },
        Waypoint {
            label: "save-flag-close",
            xz: [-13.0, 1680.0],
            tolerance: 10.0,
            settle: 90,
            capture: true,
        },
    ];

    let (mut session, _) = start_session(&request()?, || false)?;
    let mut pad = Ps2PadState::default();
    let mut waypoint = 0usize;
    let mut settle_until = None;
    let mut prior_sticks = [128; 4];
    let mut replay = Vec::<(usize, [u8; 4])>::new();
    let mut capture_ticks = Vec::<usize>::new();

    for tick in 0usize..2_400 {
        if session.world().map.displayed != Some(994) {
            return Err(io::Error::other(format!(
                "Debug R2 route left map994 at field tick {tick}: {:?}",
                session.world().map.displayed
            )));
        }
        let position = session
            .world()
            .actors
            .find_any_variant(1)
            .and_then(|id| session.world().actors.get(id))
            .map(|hero| hero.placement.position);
        let mut sticks = [128; 4];

        if tick >= 240
            && let Some(position) = position
            && waypoint < WAYPOINTS.len()
        {
            if settle_until.is_some_and(|until| tick >= until) {
                waypoint += 1;
                settle_until = None;
            }
            if waypoint < WAYPOINTS.len() && settle_until.is_none() {
                let goal = WAYPOINTS[waypoint];
                let dx = goal.xz[0] - position.x;
                let dz = goal.xz[1] - position.z;
                let distance = dx.hypot(dz);
                if distance <= goal.tolerance {
                    eprintln!(
                        "R2_VISUAL_REACHED label={} field_tick={} position={position:?} error={distance:.3}",
                        goal.label, tick
                    );
                    if goal.capture {
                        capture_ticks.extend([tick + 30, tick + 70]);
                    }
                    settle_until = Some(tick + goal.settle.max(1));
                } else {
                    let camera = session.world().camera;
                    let look_x = camera.target.x - camera.position.x;
                    let look_z = camera.target.z - camera.position.z;
                    if look_x.hypot(look_z) <= f32::EPSILON {
                        return Err(io::Error::other(format!(
                            "Debug R2 published no usable camera basis at field tick {tick}"
                        )));
                    }
                    let base = camera_base_yaw(look_x, look_z);
                    let angle = dx.atan2(dz) - base + std::f32::consts::FRAC_PI_2;
                    let radius = if distance > 80.0 { 90.0 } else { 24.0 };
                    sticks[0] = encode_native_axis(radius * angle.cos());
                    sticks[1] = encode_native_axis(radius * angle.sin());
                }
            }
        }

        if sticks != prior_sticks {
            eprintln!(
                "R2_VISUAL_PAD field_tick={tick} sample={tick}:0x0000:{}:{} position={position:?} waypoint={waypoint}",
                sticks[0], sticks[1]
            );
            replay.push((tick, sticks));
            prior_sticks = sticks;
        }
        pad.sample(true, 0, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_with_capture_feedback(&mut session)?;

        if waypoint == WAYPOINTS.len() {
            let field_pad = replay
                .iter()
                .map(|(at, sticks)| format!("{at}:0x0000:{}:{}", sticks[0], sticks[1]))
                .collect::<Vec<_>>()
                .join(",");
            let captures = capture_ticks
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(",");
            eprintln!("R2_VISUAL_REPLAY --field-pad {field_pad}");
            eprintln!("R2_VISUAL_CAPTURES field={captures}");

            for (character, label) in [
                (264, "Blackjack"),
                (2126, "save flag"),
                (2219, "healing circle"),
            ] {
                let actor = session
                    .world()
                    .actors
                    .find(character, 100)
                    .and_then(|id| session.world().actors.get(id))
                    .ok_or_else(|| io::Error::other(format!("map994 {label} actor missing")))?;
                assert_eq!(actor.action, Some(1), "map994 {label} action");
            }
            return Ok(());
        }
    }

    Err(io::Error::other(format!(
        "Debug R2 visual route did not finish within 2400 field ticks; waypoint={waypoint} settle={settle_until:?}"
    )))
}
/// Records a title-R2-to-window13 replay with the hero on the actual script117
/// floor contact and facing its authored absolute-yaw gate. The final approach
/// is deliberately due west from an east-side staging point so movement leaves
/// Jack at yaw -pi/2 before Circle is pressed. The recorder then follows live
/// script state: Circle at cursor 12, Cross while packet 19 holds cursor 436,
/// and stops only once window 13 is accepting input.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; records a Debug R2 party-selector GPU route"]
fn real_native_debug_r2_records_party_selector_route() -> io::Result<()> {
    const PARTY_SCRIPT: u32 = 117;
    const PARTY_WINDOW: u32 = 13;
    const PARTY: [f32; 2] = [-489.05798, 1549.6149];
    const ROUTE: [Waypoint; 4] = [
        Waypoint {
            label: "healing-side",
            xz: [-530.815, 1217.1014],
            tolerance: 10.0,
            settle: 0,
            capture: false,
        },
        Waypoint {
            label: "blackjack-bypass",
            xz: [-300.0, 1400.0],
            tolerance: 16.0,
            settle: 0,
            capture: false,
        },
        Waypoint {
            label: "party-east-staging",
            xz: [-420.0, PARTY[1]],
            tolerance: 3.0,
            settle: 0,
            capture: false,
        },
        Waypoint {
            label: "party-contact-west-facing",
            xz: PARTY,
            tolerance: 5.0,
            settle: 0,
            capture: false,
        },
    ];

    let (mut session, _) = start_session(&request()?, || false)?;
    let mut pad = Ps2PadState::default();
    let mut waypoint = 0usize;
    let mut prior_sample = (0u16, [128; 4]);
    let mut replay = Vec::<(usize, u16, [u8; 4])>::new();
    let mut action_down = false;
    let mut prompt_down = false;
    let mut action_presses = 0usize;
    let mut prompt_presses = 0usize;
    let mut saw_party_script = false;
    let mut route_completed_at = None;
    let party_inputs: [(&str, u16, bool); 23] = [
        ("current-blank", lycoris_engine::pad::DOWN, true),
        ("friends-remove", lycoris_engine::pad::CROSS, true),
        ("sort-race-step-1", lycoris_engine::pad::R1, false),
        ("sort-race-step-2", lycoris_engine::pad::R1, false),
        ("sort-race-step-3", lycoris_engine::pad::R1, false),
        ("sort-race-step-4", lycoris_engine::pad::R1, false),
        ("sort-race-step-5", lycoris_engine::pad::R1, false),
        ("sort-race", lycoris_engine::pad::R1, true),
        ("sort-hp-step-1", lycoris_engine::pad::L1, false),
        ("sort-hp-step-2", lycoris_engine::pad::L1, false),
        ("sort-hp-step-3", lycoris_engine::pad::L1, false),
        ("sort-hp-step-4", lycoris_engine::pad::L1, false),
        ("sort-hp", lycoris_engine::pad::L1, true),
        ("selected-info", lycoris_engine::pad::DOWN, true),
        ("assignment", lycoris_engine::pad::CROSS, true),
        ("end-step-1", lycoris_engine::pad::DOWN, false),
        ("end-step-2", lycoris_engine::pad::DOWN, false),
        ("end", lycoris_engine::pad::DOWN, true),
        ("confirm-yes", lycoris_engine::pad::CROSS, true),
        ("confirm-no", lycoris_engine::pad::DOWN, true),
        ("confirm-back", lycoris_engine::pad::CROSS, true),
        ("confirm-reopen", lycoris_engine::pad::CROSS, false),
        ("commit", lycoris_engine::pad::CROSS, true),
    ];
    let mut party_opened_at = None;
    let mut next_party_input = None;
    let mut party_input_index = 0usize;
    let mut party_captures = Vec::<(&str, usize)>::new();
    let mut initial_party = None;
    let mut assigned_party = None;

    for tick in 0usize..1_800 {
        if session.world().map.displayed != Some(994) {
            return Err(io::Error::other(format!(
                "Debug R2 party route left map994 at field tick {tick}: {:?}",
                session.world().map.displayed
            )));
        }
        let actor = session
            .world()
            .actors
            .find_any_variant(1)
            .and_then(|id| session.world().actors.get(id));
        let position = actor.map(|hero| hero.placement.position);
        let yaw = actor.map(|hero| hero.placement.posture.yaw);
        let party_slots = session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| slot.live() && slot.mode() == 3 && slot.script_number == PARTY_SCRIPT)
            .map(|slot| slot.cursor.0)
            .collect::<Vec<_>>();
        saw_party_script |= !party_slots.is_empty();

        let party_ready = session
            .world()
            .messages
            .windows
            .open_ids()
            .contains(&PARTY_WINDOW)
            && session.world().messages.windows.accepting_input();
        if party_ready && party_opened_at.is_none() {
            let cards = session.world().messages.windows.publish().camp_cards;
            let friends = cards
                .iter()
                .find(|card| {
                    card.window == PARTY_WINDOW
                        && card.party_panel
                            == Some(lycoris_engine::message::camp_windows::PartyPanel::Friends)
                })
                .ok_or_else(|| io::Error::other("window13 published no friends-list card"))?;
            initial_party = Some(friends.selected_party);
            party_opened_at = Some(tick);
            next_party_input = Some(tick + 16);
            party_captures.push(("initial-current", tick + 8));
            eprintln!(
                "R2_PARTY_READY field_tick={tick} route_completed_at={route_completed_at:?} position={position:?} yaw={yaw:?} action_presses={action_presses} prompt_presses={prompt_presses} candidates={} selected={:?}",
                friends.selector_candidate_len, friends.selected_party
            );
        }

        if let Some((label, _)) = party_captures.iter().find(|(_, at)| *at == tick) {
            let cards = session.world().messages.windows.publish().camp_cards;
            let selector = cards.iter().find(|card| {
                card.window == PARTY_WINDOW
                    && card.party_panel
                        == Some(lycoris_engine::message::camp_windows::PartyPanel::Friends)
            });
            if let Some(card) = selector {
                if *label == "assignment" {
                    assigned_party = Some(card.selected_party);
                }
                eprintln!(
                    "R2_PARTY_STAGE label={label} field_tick={tick} focus={:?} party_cursor={} friend_cursor={} friend_first={} sort_mode={} confirm_cursor={} selected={:?} candidates={:?} info={:?}",
                    card.party_focus,
                    card.party_cursor,
                    card.friend_cursor,
                    card.friend_first,
                    card.sort_mode,
                    card.confirm_cursor,
                    card.selected_party,
                    &card.selector_candidates[..usize::from(card.selector_candidate_len)],
                    card.info
                );
                match *label {
                    "current-blank" => {
                        assert_eq!(
                            card.party_focus,
                            lycoris_engine::message::camp_windows::PartyFocus::CurrentParty
                        );
                        assert_eq!(card.party_cursor, 1);
                        assert!(card.info.is_none());
                    }
                    "friends-remove" => {
                        assert_eq!(
                            card.party_focus,
                            lycoris_engine::message::camp_windows::PartyFocus::Friends
                        );
                        assert_eq!(card.friend_cursor, 0);
                        assert!(card.info.is_none());
                    }
                    "sort-race" => assert_eq!(card.sort_mode, 6),
                    "sort-hp" => assert_eq!(card.sort_mode, 1),
                    "selected-info" => assert!(card.info.is_some()),
                    "assignment" => assert_ne!(Some(card.selected_party), initial_party),
                    "end" => {
                        assert_eq!(card.party_cursor, 4);
                        assert!(card.info.is_none());
                    }
                    "confirm-yes" => {
                        assert_eq!(
                            card.party_focus,
                            lycoris_engine::message::camp_windows::PartyFocus::Confirm
                        );
                        assert_eq!(card.confirm_cursor, 0);
                    }
                    "confirm-no" => {
                        assert_eq!(
                            card.party_focus,
                            lycoris_engine::message::camp_windows::PartyFocus::Confirm
                        );
                        assert_eq!(card.confirm_cursor, 1);
                    }
                    "confirm-back" => {
                        assert_eq!(
                            card.party_focus,
                            lycoris_engine::message::camp_windows::PartyFocus::CurrentParty
                        );
                        assert_eq!(card.party_cursor, 4);
                    }
                    _ => {}
                }
            } else {
                eprintln!(
                    "R2_PARTY_STAGE label={label} field_tick={tick} window13=closed flags8064={} party={:?}",
                    session
                        .interpreter()
                        .flags
                        .get(lycoris_engine::debug_block::PARTY_SELECT_ALL_FLAG),
                    session.persistent_state().map(|state| state.config.party())
                );
            }
        }

        let selector_closed = party_input_index == party_inputs.len()
            && !session
                .world()
                .messages
                .windows
                .open_ids()
                .contains(&PARTY_WINDOW);
        let cleanup_complete = selector_closed
            && session.persistent_state().is_some_and(|state| {
                !state
                    .flags
                    .get(lycoris_engine::debug_block::PARTY_SELECT_ALL_FLAG)
                    && !state
                        .flags
                        .get(lycoris_engine::flags::GAME_MODE_CHANGED_FLAG)
                    && assigned_party.is_some_and(|selected| state.config.party()[..4] == selected)
            });
        if cleanup_complete {
            let hero = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .ok_or_else(|| io::Error::other("party cleanup removed Jack"))?;
            eprintln!(
                "R2_PARTY_VISIBILITY tick={tick} render={:?} attached={} leave_paused={} alpha={} nodes={:?} slots={party_slots:?}",
                hero.render,
                hero.data_attached,
                hero.event_leave_paused,
                hero.auto_rate.transparency_product(),
                hero.auto_rate.node_visibilities(),
            );
            assert!(
                hero.render.drawn(hero.data_attached)
                    && hero.auto_rate.transparency_product() > 0.0,
                "party cleanup left Jack invisible: {:?}",
                hero.render,
            );
            let field_pad = replay
                .iter()
                .map(|(at, mask, sticks)| format!("{at}:0x{mask:04x}:{}:{}", sticks[0], sticks[1]))
                .collect::<Vec<_>>()
                .join(",");
            let captures = party_captures
                .iter()
                .map(|(label, at)| format!("{label}:{at}"))
                .collect::<Vec<_>>()
                .join(",");
            eprintln!("R2_PARTY_REPLAY --field-pad {field_pad}");
            eprintln!("R2_PARTY_CAPTURES field={captures}");
            eprintln!(
                "R2_PARTY_COMPLETE field_tick={tick} initial={initial_party:?} assigned={assigned_party:?} party={:?}",
                session.persistent_state().map(|state| state.config.party())
            );
            return Ok(());
        }

        let mut mask = 0u16;
        let mut sticks = [128; 4];
        if next_party_input == Some(tick) && party_input_index < party_inputs.len() {
            let (label, button, capture) = party_inputs[party_input_index];
            mask = button;
            eprintln!("R2_PARTY_STAGE_INPUT label={label} field_tick={tick} mask=0x{button:04x}");
            if capture {
                party_captures.push((label, tick + 8));
            }
            party_input_index += 1;
            next_party_input = (party_input_index < party_inputs.len()).then_some(tick + 16);
        } else if party_opened_at.is_some() {
        } else if tick >= 240 && waypoint < ROUTE.len() {
            let position = position.ok_or_else(|| {
                io::Error::other(format!("Debug R2 hero missing at field tick {tick}"))
            })?;
            let goal = ROUTE[waypoint];
            let dx = goal.xz[0] - position.x;
            let dz = goal.xz[1] - position.z;
            let distance = dx.hypot(dz);
            if distance <= goal.tolerance {
                eprintln!(
                    "R2_PARTY_REACHED label={} field_tick={tick} position={position:?} yaw={yaw:?} error={distance:.3}",
                    goal.label
                );
                waypoint += 1;
                if waypoint == ROUTE.len() {
                    route_completed_at = Some(tick);
                }
            } else {
                let camera = session.world().camera;
                let look_x = camera.target.x - camera.position.x;
                let look_z = camera.target.z - camera.position.z;
                if look_x.hypot(look_z) <= f32::EPSILON {
                    return Err(io::Error::other(format!(
                        "Debug R2 published no usable camera basis at field tick {tick}"
                    )));
                }
                let base = camera_base_yaw(look_x, look_z);
                let angle = dx.atan2(dz) - base + std::f32::consts::FRAC_PI_2;
                let radius = if waypoint + 1 == ROUTE.len() {
                    60.0
                } else if distance > 80.0 {
                    90.0
                } else {
                    24.0
                };
                sticks[0] = encode_native_axis(radius * angle.cos());
                sticks[1] = encode_native_axis(radius * angle.sin());
            }
        } else if waypoint == ROUTE.len() {
            let waiting_for_action = party_slots.contains(&Some(12));
            let waiting_for_prompt =
                party_slots.contains(&Some(436)) && session.world().talk.snapshot.window_open();
            action_down = waiting_for_action && !action_down;
            prompt_down = waiting_for_prompt && !prompt_down;
            if action_down {
                mask = lycoris_engine::pad::CIRCLE;
                action_presses += 1;
            } else if prompt_down {
                mask = lycoris_engine::pad::CROSS;
                prompt_presses += 1;
            }
        }

        if (mask, sticks) != prior_sample {
            eprintln!(
                "R2_PARTY_PAD field_tick={tick} sample={tick}:0x{mask:04x}:{}:{} position={position:?} yaw={yaw:?} waypoint={waypoint} slots={party_slots:?}",
                sticks[0], sticks[1]
            );
            replay.push((tick, mask, sticks));
            prior_sample = (mask, sticks);
        }
        pad.sample(true, mask, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_with_capture_feedback(&mut session)?;
    }

    Err(io::Error::other(format!(
        "Debug R2 party route did not complete window13; waypoint={waypoint} route_completed_at={route_completed_at:?} opened_at={party_opened_at:?} input_index={party_input_index} saw_script={saw_party_script} action_presses={action_presses} prompt_presses={prompt_presses} live_slots={:?}",
        session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| slot.live())
            .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
            .collect::<Vec<_>>()
    )))
}
