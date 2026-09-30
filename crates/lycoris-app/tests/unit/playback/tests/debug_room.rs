use super::*;

const DEBUG_ROOM_MAP: u32 = 994;
const PARTY_FLOOR_SCRIPT: u32 = 117;
const PARTY_WINDOW: u32 = 13;
const PARTY_CONTACT: [f32; 3] = [-489.05798, -2.0, 1549.6149];

#[test]
#[ignore = "requires game source, LYCORIS_RESEARCH_EVENT and LYCORIS_RESEARCH_SCENE"]
fn source_event_scene_transition() -> io::Result<()> {
    let parameter = |key: &str| {
        std::env::var(key)
            .map_err(io::Error::other)?
            .parse::<u32>()
            .map_err(io::Error::other)
    };
    let event = u16::try_from(parameter("LYCORIS_RESEARCH_EVENT")?).map_err(io::Error::other)?;
    let scene = parameter("LYCORIS_RESEARCH_SCENE")?;
    let end_scene = std::env::var("LYCORIS_RESEARCH_END_SCENE")
        .ok()
        .map(|value| value.parse::<u32>().map_err(io::Error::other))
        .transpose()?;
    let continuation_ticks = std::env::var("LYCORIS_RESEARCH_TICKS")
        .ok()
        .map(|value| value.parse::<u32>().map_err(io::Error::other))
        .transpose()?
        .unwrap_or(300);
    let chooser = std::env::var("LYCORIS_RESEARCH_CHOOSER").as_deref() == Ok("1");
    let mut choices = std::env::var("LYCORIS_RESEARCH_CHOICES")
        .unwrap_or_default()
        .split(',')
        .filter(|value| !value.is_empty())
        .map(|value| value.parse::<u8>().map_err(io::Error::other))
        .collect::<io::Result<std::collections::VecDeque<_>>>()?;
    let mut answered_choice = None;
    let mut request = real_native_title_request()?;
    let (assets, _, _) = lycoris_session_assets::SourceAssets::open(&request.game_path)?;
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    let ready = seed.ready_mut().unwrap();
    ready.entry.active_map = None;
    ready.state.config.set_startup_script(event, 1);
    ready.state.set_config_event_flag(8000, chooser);
    request.accuracy_preview = true;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::DebugR2);
    request.session_seed = Some(seed);
    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut staged = false;
    let mut attached = false;
    for tick in 0..1_200 {
        let held = if chooser && tick % 32 == 16 {
            lycoris_engine::pad::CIRCLE
        } else {
            0
        };
        sample_and_run(&mut session, &mut pad, held, [128; 4])?;
        let slot = &session.world().map.slots.slots()[0];
        staged |= u32::from(slot.map) == scene && slot.status & 0x40 == 0;
        if session.world().map.displayed == Some(scene) {
            attached = true;
            assert!(staged, "source never staged its scene before attachment");
            assert_eq!(slot.status & 0x40, 0x40);
            break;
        }
    }
    assert!(
        attached,
        "source event never attached scene: {}",
        crate::lycostate::research_state::observation(&session)
    );
    let mut trace = std::env::var_os("LYCORIS_RESEARCH_OUT")
        .map(|path| {
            let path = PathBuf::from(path);
            std::fs::create_dir_all(&path)?;
            std::fs::File::create(path.join("event-continuation.jsonl"))
        })
        .transpose()?;
    for tick in 0..continuation_ticks {
        let mut held = if end_scene.is_some() && tick % 64 == 48 {
            lycoris_engine::pad::CROSS
        } else if chooser && tick % 32 == 16 {
            lycoris_engine::pad::CIRCLE
        } else {
            0
        };
        if let Some(window) = session.world().messages.windows.input_window()
            && window.id == 9
            && answered_choice != Some(window.opened_tick)
            && let Some(&row) = choices.front()
            && let Some(choice) = session.world().messages.windows.publish().message_box
        {
            held = 0;
            if tick % 8 == 0 && !choice.cursor_moving {
                held = match choice.cursor.cmp(&row) {
                    std::cmp::Ordering::Less => lycoris_engine::pad::DOWN,
                    std::cmp::Ordering::Greater => lycoris_engine::pad::UP,
                    std::cmp::Ordering::Equal => {
                        answered_choice = Some(window.opened_tick);
                        choices.pop_front();
                        lycoris_engine::pad::CROSS
                    }
                };
            }
        }
        sample_and_run(&mut session, &mut pad, held, [128; 4])?;
        if let Some(trace) = trace.as_mut() {
            use std::io::Write;
            let mut observation = crate::lycostate::research_state::observation(&session);
            observation["controlled_person_map"] = serde_json::json!(
                session
                    .world()
                    .persons
                    .get(session.world().policy.current_character)
                    .map(|person| person.map)
            );
            observation["input_context"] =
                serde_json::json!(format!("{:?}", session.world().input_context()));
            serde_json::to_writer(&mut *trace, &observation)?;
            writeln!(trace)?;
        }
    }
    assert_eq!(
        session.world().map.displayed,
        Some(end_scene.unwrap_or(scene))
    );
    assert!(
        choices.is_empty(),
        "source did not consume the requested choices"
    );
    if end_scene.is_some() {
        assert!(!session.interpreter().flags.get(0));
        assert!(!session.interpreter().flags.get(99));
        assert!(session.world().map.transition.is_none());
        assert!(session.world().map.time_transition.is_none());
        assert!(session.world().field_transition.is_none());
        assert_eq!(
            session.world().input_context(),
            lycoris_engine::pad::InputContext::Overworld
        );
    }
    eprintln!(
        "EVENT_SCENE event={event} chooser={chooser} final={}",
        crate::lycostate::research_state::observation(&session)
    );
    Ok(())
}

fn sample_and_run(
    session: &mut PlaybackSession,
    pad: &mut lycoris_engine::pad::Ps2PadState,
    held: u16,
    sticks: [u8; 4],
) -> io::Result<()> {
    pad.sample(true, held, sticks, [0; 12]);
    session.set_pad_state(*pad);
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

fn press_and_release(
    session: &mut PlaybackSession,
    pad: &mut lycoris_engine::pad::Ps2PadState,
    button: u16,
) -> io::Result<()> {
    sample_and_run(session, pad, button, [128; 4])?;
    sample_and_run(session, pad, 0, [128; 4])?;
    // The manager ignores input while its retained cursor is moving.
    for _ in 0..32 {
        let moving = session
            .world()
            .messages
            .windows
            .card_cursors()
            .iter()
            .any(|owner| owner.window == PARTY_WINDOW && owner.cursor.moving());
        if !moving {
            return Ok(());
        }
        sample_and_run(session, pad, 0, [128; 4])?;
    }
    Err(io::Error::other("party cursor did not settle after input"))
}

fn party_script_live(session: &PlaybackSession) -> bool {
    session
        .interpreter()
        .slots()
        .iter()
        .any(|slot| slot.live() && slot.mode() == 3 && slot.script_number == PARTY_FLOOR_SCRIPT)
}

fn hero_position(session: &PlaybackSession) -> io::Result<lycoris_engine::placement::Vector3> {
    session
        .world()
        .actors
        .find_any_variant(1)
        .and_then(|id| session.world().actors.get(id))
        .map(|hero| hero.placement.position)
        .ok_or_else(|| io::Error::other("debug-room hero missing"))
}

/// Starts the source map's own floor script from its RLF contact,
/// exercises the party selector through the shared pad, and proves that the authored
/// script releases ordinary field control after the selection is committed.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH source; source-derived party selector contact"]
fn real_native_debug_room_party_floor_commits_and_returns_control() -> io::Result<()> {
    let mut request = real_native_title_request()?;
    request.accuracy_preview = true;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::DebugR2);
    let (seed_session, _) = start_session(&request, || false)?;
    let mut seed = lycoris_engine::game_state::SessionSeed::Ready(Box::new(
        seed_session
            .world()
            .session_seed
            .clone()
            .ok_or_else(|| io::Error::other("Debug R2 field seed missing"))?,
    ));
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("Debug R2 field seed is not ready"))?;
    let return_location = lycoris_engine::game_state::ReturnLocation {
        map: DEBUG_ROOM_MAP,
        position: PARTY_CONTACT.map(|component| component.round() as i32),
    };
    let position = [PARTY_CONTACT[0], PARTY_CONTACT[1], PARTY_CONTACT[2], 1.0];

    let posture = [0.0, -std::f32::consts::FRAC_PI_2, 0.0, 1.0];
    ready.entry.active_map = Some(DEBUG_ROOM_MAP);
    ready.entry.return_location = Some(return_location);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(return_location);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    ready.state.config.set_startup_script(0, 0);
    // The fixture begins after field entry, with no event or map transition
    // owning the pad. The initializer's pending startup gates do not apply.
    ready.state.set_config_event_flag(0, false);
    ready
        .state
        .set_config_event_flag(lycoris_engine::flags::GAME_MODE_CHANGED_FLAG, false);
    request.session_seed = Some(seed);

    let (mut session, facts) = start_session(&request, || false)?;
    let initial_party = session
        .persistent_state()
        .ok_or_else(|| io::Error::other("Debug R2 persistent state missing"))?
        .config
        .party();
    let initial_recruited = session
        .persistent_state()
        .ok_or_else(|| io::Error::other("Debug R2 persistent state missing"))?
        .people
        .iter()
        .map(|person| person.recruited())
        .collect::<Vec<_>>();
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut saw_script = false;
    let mut action_attempts = 0usize;
    let mut action_down = false;
    let mut prompt_attempts = 0usize;
    let mut prompt_down = false;
    let mut ready_tick = None;
    for tick in 0usize..1_200 {
        let waiting_for_action = session.interpreter().slots().iter().any(|slot| {
            slot.live()
                && slot.mode() == 3
                && slot.script_number == PARTY_FLOOR_SCRIPT
                && slot.cursor.0 == Some(12)
        });
        let waiting_for_prompt = session.interpreter().slots().iter().any(|slot| {
            slot.live()
                && slot.mode() == 3
                && slot.script_number == PARTY_FLOOR_SCRIPT
                && slot.cursor.0 == Some(436)
        }) && session.world().talk.snapshot.window_open();

        let try_contact =
            !saw_script && !session.world().talk.snapshot.window_open() && tick % 8 == 0;
        action_down = (waiting_for_action || try_contact) && !action_down;
        prompt_down = waiting_for_prompt && !prompt_down;
        let held = if action_down {
            action_attempts += 1;
            lycoris_engine::pad::CIRCLE
        } else if prompt_down {
            prompt_attempts += 1;
            lycoris_engine::pad::CROSS
        } else {
            0
        };
        sample_and_run(&mut session, &mut pad, held, [128; 4])?;
        saw_script |= party_script_live(&session);
        if session
            .world()
            .messages
            .windows
            .open_ids()
            .contains(&PARTY_WINDOW)
            && session.world().messages.windows.accepting_input()
        {
            ready_tick = Some(tick);
            break;
        }
    }
    if !saw_script {
        print_title_failure("PARTY_SOURCE_CONTACT", &session);
        eprintln!(
            "PARTY_SOURCE {:?} map={:?} hero={:?} windows={:?} input={:?} flags={:?} floor={:?}",
            facts.build,
            session.world().map.displayed,
            hero_position(&session),
            session.world().messages.windows.open_ids(),
            session.world().input_context(),
            session
                .persistent_state()
                .map(|state| (state.flags.get(0), state.flags.get(99))),
            session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .map(|hero| (
                    hero.floor.attribute,
                    hero.floor.land_event,
                    hero.floor.land_normal,
                    hero.halt_mask
                )),
        );
    }
    assert!(
        saw_script,
        "the source-derived map994 contact must start mode3/script117"
    );
    assert!(
        action_attempts > 0,
        "mode3/script117 must reach its authored talk/action-button gate"
    );
    assert!(
        prompt_attempts > 0,
        "mode3/script117 must present and acknowledge its authored instruction prompt"
    );
    let ready_tick = ready_tick.ok_or_else(|| {
        io::Error::other(format!(
            "mode3/script117 never presented accepting window13; live_slots={:?}",
            session
                .interpreter()
                .slots()
                .iter()
                .filter(|slot| slot.live())
                .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
                .collect::<Vec<_>>()
        ))
    })?;

    // Allow the source entry animation and manager initialization to settle
    // before capturing the panel or applying the selection sequence.
    for _ in 0..24 {
        sample_and_run(&mut session, &mut pad, 0, [128; 4])?;
    }

    let assets = crate::live_message::OverlayAssets::load_with_font(
        &request.game_path,
        &crate::live_message::MessageFontRequest::default(),
    )?;
    let presented = crate::live_message::compose_presented_with_name_asset(
        &assets,
        &session.world().talk.snapshot,
        None,
        crate::live_message::PublishedNameAsset::default(),
        &[None, None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(
        presented.item_card_quads > 0,
        "the active source party selector must contribute its visible card: {:?}",
        presented.diagnostics,
    );
    eprintln!(
        "PARTY_SOURCE {:?} ready={} cards={} quads={}",
        facts.build,
        ready_tick,
        session.world().talk.snapshot.windows.camp_cards.len(),
        presented.item_card_quads,
    );
    if let Some(output) = std::env::var_os("LYCORIS_APP_TEST_OUTPUT") {
        let output = PathBuf::from(output);
        std::fs::create_dir_all(&output)?;
        crate::window_visual_verification::compose(&presented.items, &presented.images)?
            .save(&output.join(format!("party-source-{:?}.png", facts.build)))?;
        std::fs::write(
            output.join(format!("party-source-{:?}.json", facts.build)),
            serde_json::to_vec_pretty(&serde_json::json!({
                "build": format!("{:?}", facts.build),
                "tick": session.tick().0,
                "card_quads": presented.item_card_quads,
                "diagnostics": presented.diagnostics,
            }))?,
        )?;
    }

    let card = session
        .world()
        .messages
        .windows
        .publish()
        .camp_cards
        .into_iter()
        .find(|card| {
            card.window == PARTY_WINDOW
                && card.party_panel
                    == Some(lycoris_engine::message::camp_windows::PartyPanel::Friends)
        })
        .ok_or_else(|| io::Error::other("window13 published no friends-list card"))?;
    let candidates = &card.selector_candidates[..usize::from(card.selector_candidate_len)];
    let current_character = session
        .persistent_state()
        .ok_or_else(|| io::Error::other("Debug R2 persistent state missing"))?
        .config
        .current_character();
    let target_row = candidates
        .iter()
        .position(|candidate| *candidate != 0 && !card.selected_party.contains(candidate))
        .ok_or_else(|| {
            io::Error::other(format!(
                "Debug R2 roster has no unselected friend: candidates={candidates:?} selected={:?} current={current_character}",
                card.selected_party
            ))
        })?;
    // Current-party starts on protected Jack. Move to the first empty slot,
    // transfer focus right, then select the unjoined friend.
    press_and_release(&mut session, &mut pad, lycoris_engine::pad::DOWN)?;
    press_and_release(&mut session, &mut pad, lycoris_engine::pad::CROSS)?;
    for _ in 0..target_row {
        press_and_release(&mut session, &mut pad, lycoris_engine::pad::DOWN)?;
    }
    press_and_release(&mut session, &mut pad, lycoris_engine::pad::CROSS)?;
    let selected_after_cross = session
        .world()
        .messages
        .windows
        .publish()
        .camp_cards
        .into_iter()
        .find(|card| {
            card.window == PARTY_WINDOW
                && card.party_panel
                    == Some(lycoris_engine::message::camp_windows::PartyPanel::Friends)
        })
        .map(|card| card.selected_party)
        .ok_or_else(|| {
            io::Error::other("window13 closed before the changed party was published")
        })?;
    assert_ne!(
        selected_after_cross, card.selected_party,
        "Cross must assign the selected friend to the chosen party slot"
    );

    // Circle opens the native Continue with this party? child; Cross accepts
    // its default Yes row and only then publishes result 1.
    press_and_release(&mut session, &mut pad, lycoris_engine::pad::CIRCLE)?;
    press_and_release(&mut session, &mut pad, lycoris_engine::pad::CROSS)?;
    let mut closed_tick = None;
    for tick in 0usize..600 {
        sample_and_run(&mut session, &mut pad, 0, [128; 4])?;
        let cleanup_complete = session.persistent_state().is_some_and(|state| {
            !state
                .flags
                .get(lycoris_engine::debug_block::PARTY_SELECT_ALL_FLAG)
                && !state
                    .flags
                    .get(lycoris_engine::flags::GAME_MODE_CHANGED_FLAG)
                && state.config.party()[..4] == selected_after_cross
        });
        if !session
            .world()
            .messages
            .windows
            .open_ids()
            .contains(&PARTY_WINDOW)
            && cleanup_complete
        {
            closed_tick = Some(tick);
            break;
        }
    }
    let closed_tick = closed_tick.ok_or_else(|| {
        let flags = session
            .persistent_state()
            .map(|state| {
                (
                    state
                        .flags
                        .get(lycoris_engine::debug_block::PARTY_SELECT_ALL_FLAG),
                    state
                        .flags
                        .get(lycoris_engine::flags::GAME_MODE_CHANGED_FLAG),
                )
            })
            .unwrap_or((false, false));
        io::Error::other(format!(
            "window13/script117 cleanup did not finish after Yes; windows={:?} flags8064/99={flags:?} live_slots={:?}",
            session.world().messages.windows.open_ids(),
            session
                .interpreter()
                .slots()
                .iter()
                .filter(|slot| slot.live())
                .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
                .collect::<Vec<_>>()
        ))
    })?;
    let committed_party = session
        .persistent_state()
        .ok_or_else(|| io::Error::other("Debug R2 persistent state missing after selector"))?
        .config
        .party();
    assert_eq!(
        &committed_party[..4],
        &selected_after_cross,
        "window13 must reflect its four selected members into config"
    );
    assert_eq!(
        committed_party[4], initial_party[4],
        "the selector must preserve native config party word five"
    );
    assert_ne!(
        committed_party, initial_party,
        "the changed selector result must update the persistent roster"
    );
    let final_state = session
        .persistent_state()
        .ok_or_else(|| io::Error::other("Debug R2 persistent state missing after selector"))?;
    assert!(
        !final_state
            .flags
            .get(lycoris_engine::debug_block::PARTY_SELECT_ALL_FLAG),
        "script117 must clear its temporary debug-party flag before returning"
    );
    let final_recruited = final_state
        .people
        .iter()
        .map(|person| person.recruited())
        .collect::<Vec<_>>();
    assert_eq!(
        final_recruited, initial_recruited,
        "the debug-party override must not persistently recruit characters"
    );

    let origin = hero_position(&session)?;
    let mut max_distance = 0.0f32;
    for tick in 0usize..120 {
        let sticks = if tick < 60 {
            [128, 0, 128, 128]
        } else {
            [128, 255, 128, 128]
        };
        sample_and_run(&mut session, &mut pad, 0, sticks)?;
        let position = hero_position(&session)?;
        max_distance = max_distance.max((position.x - origin.x).hypot(position.z - origin.z));
    }
    assert_eq!(session.world().map.displayed, Some(DEBUG_ROOM_MAP));
    assert!(
        !session
            .world()
            .messages
            .windows
            .open_ids()
            .contains(&PARTY_WINDOW),
        "floor117 must not reopen the selector while ordinary field movement resumes"
    );
    // A fresh script117 may immediately rearm at cursor 12 while Jack is
    // still standing on the floor contact. That idle contact listener is
    // expected and must not be confused with the completed selector run.
    let final_flags = &session
        .persistent_state()
        .ok_or_else(|| io::Error::other("Debug R2 persistent state missing after movement"))?
        .flags;
    assert!(
        !final_flags.get(lycoris_engine::debug_block::PARTY_SELECT_ALL_FLAG)
            && !final_flags.get(lycoris_engine::flags::GAME_MODE_CHANGED_FLAG),
        "the completed selector must leave debug-party and field-control flags clear"
    );
    assert!(
        max_distance > 1.0,
        "ordinary analog pad remained movement-locked after floor117: max_distance={max_distance}"
    );
    eprintln!(
        "PARTY_SOURCE {:?} ready_tick={ready_tick} action_attempts={action_attempts} prompt_attempts={prompt_attempts} closed_tick={closed_tick} target_row={target_row} initial={initial_party:?} committed={committed_party:?} moved={max_distance}",
        facts.build
    );
    Ok(())
}
