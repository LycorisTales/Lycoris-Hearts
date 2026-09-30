use super::*;
use crate::{
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    message::window::message as window_message,
};

struct Assets;
impl EventAssets for Assets {}

fn seeded_world() -> io::Result<World> {
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "p00-guard-fixture".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    Ok(world)
}

fn window_parameter(id: u32, word: u32) -> DecodedCommand {
    DecodedCommand {
        offset: 0x40,
        header: 0x1b | (1 << 16),
        opcode: 0x1b,
        argument: 1,
        operand_count: 2,
        keep_going: false,
        operands: vec![id | ((window_message::SET_PARAMETER as u32) << 16), word],
    }
}

#[test]
fn window_20_accepts_native_in_abort_and_select_parameters() -> io::Result<()> {
    let mut world = seeded_world()?;
    world
        .messages
        .windows
        .set_overlay_running(crate::message::window::Overlay::Field, true);
    let mut assets = Assets;
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 1,
        script: 7,
    };
    let join = window_parameter(20, 6);
    // An absent window answers the manager's native no-op arm.
    world.window_dispatch(&mut assets, origin, &join, None)?;
    world.window_send(20, window_message::START, None);
    world.window_dispatch(&mut assets, origin, &join, None)?;
    assert_eq!(
        world
            .messages
            .windows
            .get(20)
            .and_then(|process| match &process.state {
                crate::message::window::WindowProcessState::CampStyle(window) =>
                    Some(window.character),
                _ => None,
            }),
        Some(6)
    );

    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([6, 0, 0, 0, 0]);
    world.window_dispatch(&mut assets, origin, &join, None)?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([1, 2, 3, 4, 0]);
    world.window_dispatch(&mut assets, origin, &join, None)?;
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn warp_parameter_reaches_the_live_native_cursor_window() -> io::Result<()> {
    let mut world = seeded_world()?;
    world
        .messages
        .windows
        .set_overlay_running(crate::message::window::Overlay::Field, true);
    let mut assets = Assets;
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 1,
        script: 7,
    };
    let command = window_parameter(18, 3);
    world.window_dispatch(&mut assets, origin, &command, None)?;
    world.window_send(18, window_message::START, None);
    world.window_dispatch(&mut assets, origin, &command, None)?;
    let process = world.messages.windows.get(18).expect("live warp process");
    let crate::message::window::WindowProcessState::CampStyle(window) = &process.state else {
        panic!("warp class should be a camp-style process")
    };
    assert_eq!(window.warp_point, 3);
    Ok(())
}

#[test]
fn live_warp_analog_stops_before_a_fabricated_destination() -> io::Result<()> {
    let mut world = seeded_world()?;
    world
        .messages
        .windows
        .set_overlay_running(crate::message::window::Overlay::Field, true);
    assert!(
        world
            .messages
            .windows
            .send(0, 18, window_message::START, None)
    );
    assert!(
        world
            .messages
            .windows
            .send(0, 18, window_message::OPEN, None)
    );
    for tick in 1..=4 {
        world.messages.windows.run(tick, 1.0, None, None);
    }
    world.run_input = Some(crate::message::WindowInput::Down);
    let mut random = crate::rng::EngineRandom::from_seed(17);
    world.run_windows(&mut Assets, None, 1.0, &mut random)?;
    assert_eq!(
        world.messages.windows.result, 0,
        "unbound D-pad direction does not fabricate free-cursor movement"
    );
    world.warp_axis = [70, 0];
    let error = world
        .run_windows(&mut Assets, None, 1.0, &mut random)
        .unwrap_err();
    assert!(error.to_string().contains("WG03"), "{error}");
    assert_eq!(
        world.messages.windows.result, 0,
        "no destination result may be published from a guessed linear cursor"
    );
    Ok(())
}

#[test]
fn warp_opener_attaches_source_filtered_points_before_start() -> io::Result<()> {
    use std::sync::Arc;
    struct WarpAssets;
    impl EventAssets for WarpAssets {
        fn character_action_message_bytes(
            &mut self,
            character: (u16, u16),
            action: u16,
        ) -> io::Result<Option<Arc<[u8]>>> {
            assert_eq!(character, (7, 0));
            assert_eq!(action, 11);
            Ok(Some(Arc::from(&b"live actor action RMF"[..])))
        }
        fn warp_region(
            &mut self,
            region: u8,
        ) -> io::Result<Option<crate::message::warp::WarpRegion>> {
            assert_eq!(region, 1);
            let mut member = Vec::from(3u32.to_le_bytes());
            for id in 1..=3u16 {
                let mut row = [0u8; 16];
                row[..2].copy_from_slice(&(1000 + id).to_le_bytes());
                // Distinct points 100 apart with a 15-unit hover radius.
                row[2..4].copy_from_slice(&(100 * id as i16).to_le_bytes());
                row[6..8].copy_from_slice(&15u16.to_le_bytes());
                row[10] = 1;
                row[14..16].copy_from_slice(&id.to_le_bytes());
                member.extend_from_slice(&row);
            }
            crate::message::warp::WarpRegion::parse(&member, Arc::from(&b"RMF1"[..])).map(Some)
        }
    }
    let mut world = seeded_world()?;
    world.policy.window_auto_confirm = None;
    let crate::actors::CreateOutcome::Created(actor) = world.actors.create(7, 0, None, 0)? else {
        panic!("action actor not created")
    };
    world.actors.get_mut(actor).unwrap().action = Some(11);
    world.slot_defaults = (7, 0);
    for flag in 1600..=1602 {
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .flags
            .set(flag, true);
    }
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .flags
        .set(4659, true); // ID2 has no cursor point
    world
        .messages
        .windows
        .set_overlay_running(crate::message::window::Overlay::Field, true);
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 1,
        script: 7,
    };
    let opener = DecodedCommand {
        offset: 0x40,
        header: 0x1b,
        opcode: 0x1b,
        argument: 0,
        operand_count: 1,
        keep_going: false,
        operands: vec![0x0001_0012],
    };
    world.window_dispatch(&mut WarpAssets, origin, &opener, None)?;
    let process = world
        .messages
        .windows
        .get(18)
        .expect("warp process started");
    let crate::message::window::WindowProcessState::CampStyle(window) = &process.state else {
        panic!("warp state missing")
    };
    assert_eq!(world.messages.windows.session_warp_selected, vec![1, 2, 3]);
    assert_eq!(world.messages.windows.session_warp_cursor_ids, vec![1, 3]);
    assert_eq!(
        world
            .talk_resources
            .ready_bytes(0)
            .map(|bytes| bytes.as_ref()),
        Some(&b"live actor action RMF"[..])
    );
    assert_eq!(
        world.talk_resources.ready_bytes(0),
        world.clone().talk_resources.ready_bytes(0)
    );
    assert_eq!(window.warp_points(), None, "frame-in has not run yet");
    assert!(
        process.text.is_empty(),
        "the source RMF has no name packets"
    );
    world.window_send(18, window_message::OPEN, None);
    for tick in 1..=4 {
        world.messages.windows.run(tick, 1.0, None, None);
    }
    let mut random = crate::rng::EngineRandom::from_seed(17);
    let mut left_from_absent_default = world.clone();
    left_from_absent_default.run_input = Some(crate::message::WindowInput::PreviousTab);
    left_from_absent_default.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    let left_target = left_from_absent_default
        .messages
        .windows
        .get(18)
        .and_then(|process| match &process.state {
            crate::message::window::WindowProcessState::CampStyle(window) => {
                Some((window.warp_cursor, window.warp_target))
            }
            _ => None,
        });
    assert_eq!(
        left_target,
        Some((u8::MAX, 2)),
        "L1 from -1 targets the last cursor-present ID while SetMove runs"
    );
    world.run_input = Some(crate::message::WindowInput::NextTab);
    world.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    for _ in 0..6 {
        world.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    }
    let first = world
        .messages
        .windows
        .get(18)
        .and_then(|process| match &process.state {
            crate::message::window::WindowProcessState::CampStyle(window) => {
                Some(window.warp_cursor)
            }
            _ => None,
        });
    assert_eq!(
        first,
        Some(0),
        "R1 from an absent default settles on the first point"
    );
    world.run_input = Some(crate::message::WindowInput::NextTab);
    world.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    let checkpoint = world.clone();
    world.run_input = Some(crate::message::WindowInput::Confirm);
    world.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    assert_eq!(
        world
            .messages
            .windows
            .get(18)
            .and_then(|process| match &process.state {
                crate::message::window::WindowProcessState::CampStyle(window) =>
                    Some(window.result),
                _ => None,
            }),
        Some(0),
        "a moving free cursor does not confirm a destination"
    );
    for _ in 0..5 {
        world.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    }
    let selected = world
        .messages
        .windows
        .get(18)
        .and_then(|process| match &process.state {
            crate::message::window::WindowProcessState::CampStyle(window) => {
                Some(window.warp_cursor)
            }
            _ => None,
        });
    assert_eq!(
        selected,
        Some(2),
        "native R1 skips ID2 after SetMove(6) settles"
    );
    world.run_input = Some(crate::message::WindowInput::Confirm);
    world.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    world.window_send(18, window_message::PUBLISH_RESULT, None);
    assert_eq!(world.messages.windows.result, 5, "authored ID3 plus two");
    let mut restored = checkpoint;
    for _ in 0..6 {
        restored.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    }
    restored.run_input = Some(crate::message::WindowInput::Confirm);
    restored.run_windows(&mut WarpAssets, None, 1.0, &mut random)?;
    restored.window_send(18, window_message::PUBLISH_RESULT, None);
    assert_eq!(
        restored.messages.windows.result,
        world.messages.windows.result
    );
    Ok(())
}

#[test]
fn taken_jump_resolves_destination_packet_proper_before_continuation() -> io::Result<()> {
    use crate::message::{AttachMode, MessageAsset, SpeakerEntry, TalkRmfRequest};
    use std::sync::Arc;
    struct Names;
    impl EventAssets for Names {}
    let first: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 0, 0x0f, 0x25, 0, 0, 0, 0, 0, 0];
    let mut second = vec![
        2, 0, 0, 0, 0, 0, 0, 0, 0x0f, 0x25, 0, 0, 0, 0, 0x0f, 0x66, 0, 0, 7, 0,
    ];
    second.extend_from_slice(&[0; 8]);
    second.extend_from_slice(&[0, 0]);
    let second_offset = 0x20 + first.len() as u32;
    let mut resource = vec![0u8; 0x20];
    resource[..4].copy_from_slice(b"RMF1");
    resource[0x10..0x14].copy_from_slice(&2u32.to_le_bytes());
    resource[0x18..0x1c].copy_from_slice(&0x20u32.to_le_bytes());
    resource[0x1c..0x20].copy_from_slice(&second_offset.to_le_bytes());
    resource.extend_from_slice(&first);
    resource.extend_from_slice(&second);
    let asset = MessageAsset {
        resource_bytes: Some(Arc::from(resource)),
        packet: Arc::from(first),
        simple_packets: Arc::default(),
        local_tiles: None,
        table_base: Some(lycoris_formats::rmf::TableBase::English),
    };
    let request = TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        explicit_character: false,
        packet: 0,
        raise_obi: false,
        argument5: false,
    };
    let mut world = seeded_world()?;
    let name = &mut world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(7)
        .unwrap()
        .prefix_mut()[0x2c..0x4c];
    name.fill(0);
    name[..2].copy_from_slice(&0x60u16.to_le_bytes());
    name[2..4].copy_from_slice(&0x61u16.to_le_bytes());
    assert!(world.talk.start_asset(&request, asset, 0, 7)?);
    world.talk.retarget_jump(second_offset + 8)?;
    world.resolve_talk_proper(&mut Names, &[0; 256])?;
    world
        .talk
        .resume_jump(None, 1, &mut crate::message::talk::NoVoiceSink)?;
    assert_eq!(world.talk.stream_packet_index, 1);
    assert_eq!(world.talk.runtime.snapshot(1).total, 2);
    Ok(())
}

#[test]
fn proper_current_speaker_follows_two_callbacks_in_one_packet() -> io::Result<()> {
    use crate::message::{AttachMode, SpeakerEntry, TalkRmfRequest};
    let mut world = seeded_world()?;
    for (character, words) in [(7, vec![0x61u16, 0x62]), (8, vec![0x71u16, 0x72, 0x73])] {
        let name = &mut world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(character)
            .unwrap()
            .prefix_mut()[0x2c..0x4c];
        name.fill(0);
        for (at, word) in words.into_iter().enumerate() {
            name[at * 2..at * 2 + 2].copy_from_slice(&word.to_le_bytes());
        }
    }
    let mut packet = vec![0, 0, 0, 0, 2, 0, 0, 0];
    packet.extend_from_slice(&[7, 0, 0, 0, 8, 0, 0, 0]);
    packet.extend_from_slice(&[0x0f, 0x25, 0, 0, 0, 0]);
    packet.extend_from_slice(&[0x0e, 0x20, 1, 0, 0, 0]);
    packet.extend_from_slice(&[0x0f, 0x66, 0, 0, 0xb2, 0x26]); // 9906
    packet.extend_from_slice(&[0; 8]); // 0F 66 declares fourteen bytes
    packet.extend_from_slice(&[0x0e, 0x20, 2, 0, 0, 0]);
    packet.extend_from_slice(&[0x0f, 0x66, 0, 0, 0xb2, 0x26]); // 9906 again
    packet.extend_from_slice(&[0; 8]);
    packet.extend_from_slice(&[0, 0]);
    let request = TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        explicit_character: false,
        packet: 0,
        raise_obi: false,
        argument5: false,
    };
    assert!(world.talk.start(&request, packet.into(), 0, 1)?);
    let mut max_revealed = 0;
    let mut max_laid = 0;
    let mut checkpoint = None;
    for tick in 1..=128 {
        world.resolve_talk_proper(&mut Assets, &[0; 256])?;
        world.talk.step(1.0, tick, false)?;
        let snapshot = world.talk.runtime.snapshot(tick);
        max_revealed = max_revealed.max(snapshot.revealed);
        max_laid = max_laid.max(snapshot.total);
        if max_revealed == 1 && checkpoint.is_none() {
            checkpoint = Some((tick, world.clone()));
        }
        if max_revealed == 5 {
            break;
        }
    }
    assert_eq!(
        max_revealed, 5,
        "each 9906 callback must use the speaker selected just before it"
    );
    assert_eq!(
        max_laid, 5,
        "the visible page reserves both active speaker names"
    );
    let (checkpoint_tick, mut restored) = checkpoint.expect("first speaker's Proper is mid-flight");
    let mut restored_revealed = 0;
    for tick in checkpoint_tick + 1..=128 {
        restored.resolve_talk_proper(&mut Assets, &[0; 256])?;
        restored.talk.step(1.0, tick, false)?;
        restored_revealed = restored_revealed.max(restored.talk.runtime.snapshot(tick).revealed);
        if restored_revealed == 5 {
            break;
        }
    }
    assert_eq!(
        restored_revealed, 5,
        "checkpoint resumes both callback-selected names"
    );
    Ok(())
}

#[test]
fn script_release_guards_only_matching_live_script_talk() -> io::Result<()> {
    use crate::message::{AttachMode, SpeakerEntry, TalkRmfRequest};
    let mut world = seeded_world()?;
    let mut assets = Assets;
    let request = TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        explicit_character: false,
        packet: 0,
        raise_obi: false,
        argument5: false,
    };
    let bytes: std::sync::Arc<[u8]> = vec![
        0, 0, 0, 0, 0, 0, 0, 0, // packet header, no speakers
        0x0f, 0x25, 0, 0, 0, 0, // sentence
        0x0f, 0x20, 1, 0, 0, 0, // wait
        0, 0, // end
    ]
    .into();
    assert!(world.talk.start(&request, bytes, 0, 1)?);
    world.talk.origin_script = Some(7);
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 1,
        script: 7,
    };
    world.execute(
        &mut assets,
        EngineRequest::ReleaseScriptBuffer { origin, script: 8 },
    )?;
    assert!(world.accuracy_fault.is_none());
    world.execute(
        &mut assets,
        EngineRequest::ReleaseScriptBuffer { origin, script: 7 },
    )?;
    assert_eq!(
        world
            .accuracy_fault
            .as_ref()
            .map(|fault| fault.finding.as_str()),
        Some("SC22")
    );
    Ok(())
}

#[test]
fn reaction_clock_gate_preserves_counters_without_an_accuracy_stop() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.talk_action_running = true;
    let flags = crate::flags::EventFlags::from_words([0; 256]);
    world.advance_world_clock_gated(1.0, &flags);
    assert!(
        world.accuracy_fault.is_none(),
        "disabled counters are native no-ops"
    );

    world.map.world_clock.set_running(0, true);
    world.advance_world_clock_gated(1.0, &flags);
    assert!(world.accuracy_fault.is_none());
    assert_eq!(world.map.world_clock.counter(0), 0);
}

#[test]
fn money_window_waits_for_a_real_animation_receipt() -> io::Result<()> {
    let mut world = seeded_world()?;
    world
        .messages
        .windows
        .set_overlay_running(crate::message::window::Overlay::Field, true);
    let mut assets = Assets;
    let mut random = crate::rng::EngineRandom::from_seed(17);
    world.window_send(2, window_message::START, None);
    world.window_send(2, window_message::SHOW, None);
    world.window_send(2, window_message::OPEN, None);
    let mut refused = None;
    for _ in 0..8 {
        match world.run_windows(&mut assets, None, 1.0, &mut random) {
            Ok(()) => {}
            Err(error) => {
                refused = Some(error);
                break;
            }
        }
    }
    let error = refused.unwrap_or_else(|| {
        panic!(
            "live money card must reach first Work: {:?}",
            world
                .messages
                .windows
                .get(2)
                .map(|process| match &process.state {
                    crate::message::window::WindowProcessState::CampStyle(window) => (
                        window.state,
                        window.frame,
                        window.card.is_some(),
                        window.money_status,
                        window.flags
                    ),
                    _ => panic!("wrong process"),
                })
        )
    });
    assert!(error.to_string().contains("WG08"), "{error}");
    Ok(())
}

#[test]
fn equipment_effect_guard_preserves_native_absent_owner_and_empty_effect() -> io::Result<()> {
    use crate::{
        inventory::ItemInfo,
        world::special_effects::{CharacterEffects, SpecialEffectCollection},
    };
    fn world(effect: u16, manager: bool) -> io::Result<World> {
        let mut raw = vec![0u8; ITEM_PARAMETER_BYTES];
        raw[28 + 0x14] = 0x10; // kind 1
        raw[28 + 0x16] = 8; // equippable
        raw[28 + 6..28 + 8].copy_from_slice(&effect.to_le_bytes());
        let mut seed = SessionSeed::blank(GameBuild::Usa, "in02-fixture".into(), raw.into())?;
        let ready = seed.ready_mut().unwrap();
        ready.state.config.set_party([6, 0, 0, 0, 0]);
        ready.state.people.get_mut(6).unwrap().inventory.first[0] = ItemInfo([1, 0, 1, 0]);
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.install_session_seed(seed.ready().unwrap().clone());
        if manager {
            world.special_effects = Some(SpecialEffectCollection {
                equipment_owned: false,
                run_halt: 0,
                hunter_count: 0,
                skill_parameters: Vec::new(),
                owners: vec![CharacterEffects {
                    character: 6,
                    variant: 0,
                    elements: Vec::new(),
                }],
            });
        }
        Ok(world)
    }
    let request = crate::equipment::EquipmentRequest {
        character: 6,
        variant: 0,
        item: 1,
        update_inventory_equipment: true,
        equipment_flags: 1,
        display_type: 0,
        display_operation: 0,
    };
    let mut assets = Assets;
    let mut owned = world(0x2071, true)?;
    let error = owned.apply_equipment(&mut assets, request).unwrap_err();
    assert!(error.to_string().contains("IN02"), "{error}");
    assert_eq!(
        owned
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(6)
            .unwrap()
            .inventory
            .first[0]
            .0[3]
            & 1,
        0
    );

    let mut absent = world(0x2071, false)?;
    absent.apply_equipment(&mut assets, request)?;
    assert_eq!(
        absent
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(6)
            .unwrap()
            .inventory
            .first[0]
            .0[3]
            & 1,
        1
    );

    let mut empty = world(0, true)?;
    empty.apply_equipment(&mut assets, request)?;
    assert!(empty.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn battle_window_stops_only_when_opaque_run_is_live() -> io::Result<()> {
    let mut world = seeded_world()?;
    world
        .messages
        .windows
        .set_overlay_running(crate::message::window::Overlay::Battle, true);
    let mut assets = Assets;
    let mut random = crate::rng::EngineRandom::from_seed(17);
    world.run_windows(&mut assets, None, 1.0, &mut random)?;
    world.window_send(8, window_message::START, None);
    let error = world
        .run_windows(&mut assets, None, 1.0, &mut random)
        .unwrap_err();
    assert!(error.to_string().contains("WG09"), "{error}");
    assert_eq!(
        world.messages.windows.get(8).map(|p| match &p.state {
            crate::message::window::WindowProcessState::Opaque(w) => w.runs,
            _ => panic!("battle window was not opaque"),
        }),
        Some(0)
    );
    Ok(())
}

#[test]
fn talk_load_data_latches_typed_source_refusal_before_generic_diagnosis() -> io::Result<()> {
    let mut world = seeded_world()?;
    let mut assets = Assets;
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 1,
        script: 7,
    };
    let command = DecodedCommand {
        offset: 0x40,
        header: 0x88,
        opcode: 0x88,
        argument: 0,
        operand_count: 0,
        keep_going: false,
        operands: vec![],
    };
    let before = world.messages.unresolved_commands;
    world.message_command(&mut assets, origin, &command, None, None)?;
    let fault = world
        .accuracy_fault
        .as_ref()
        .expect("strict WG13 refusal latched");
    assert_eq!(fault.finding, "WG13");
    assert_eq!(world.messages.unresolved_commands, before);
    Ok(())
}

#[test]
fn seeded_message_speed_three_consumes_glyph_without_drawing() -> io::Result<()> {
    use crate::{
        game_state::ConfigState,
        message::{AttachMode, SpeakerEntry, TalkRmfRequest},
    };
    let mut world = seeded_world()?;
    let mut config = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .config
        .bytes()
        .to_vec();
    config[0] = (config[0] & !0x30) | 0x30;
    world.session_seed.as_mut().unwrap().state.config = ConfigState::from_bytes(&config)?;
    let request = TalkRmfRequest {
        attach_mode: AttachMode::ScriptMessages,
        character: SpeakerEntry {
            character: 1,
            variant: 0,
        },
        explicit_character: false,
        packet: 0,
        raise_obi: false,
        argument5: false,
    };
    let bytes: std::sync::Arc<[u8]> = vec![
        1, 0, 0, 0, 0, 0, 0, 0, // one glyph, no speakers
        0x0f, 0x25, 0, 0, 1, 0, // sentence
        0x60, 0, // glyph
        0x0f, 0x20, 1, 0, 0, 0, // wait
        0, 0,
    ]
    .into();
    assert!(world.talk.start(&request, bytes, 0, 1)?);
    let mut assets = Assets;
    let mut random = crate::rng::EngineRandom::from_seed(17);
    for _ in 0..4 {
        world.run_message(&mut assets, 1.0, &mut random)?;
    }
    assert_eq!(world.talk.runtime.config.message_speed, 3);
    assert_eq!(
        world.talk.snapshot.revealed, 0,
        "native speed 3 consumes the glyph callback without drawing it"
    );
    Ok(())
}
