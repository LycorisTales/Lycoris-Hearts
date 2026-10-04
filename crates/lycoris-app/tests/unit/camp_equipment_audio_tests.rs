//! Original-USA entry and ordinary-save acceptance. The tests are ignored unless
//! an explicit read-only LYCORIS_GAME_PATH is supplied.
use crate::playback::{DEFAULT_WORLD_CLOCK_TICKS, PlayRequest, start_session};
use lycoris_core::GameBuild;
use lycoris_engine::movie::{MovieFeedback, MovieFeedbackKind, MovieRequestKind};
use lycoris_engine::{
    game_state::SeedSource,
    normal_save::{SaveDecision, SaveOutcome, SaveStore},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

fn source_request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH original USA source required"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
        game_path,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: true,
        world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        session_seed: None,
        field_entry: Some(SeedSource::NewGame),
        normal_playtime: Some(0),
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: false,
        window_auto_confirm: None,
        message_auto_advance: false,
        preload_trigger_map: false,
        starting_map: None,
    })
}

/// Acceptance through the FreshR1 title/field input route, never a savestate.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; field/menu acceptance in accuracy preview"]
fn usa_camp_fixes_retain_pose_emit_se_and_browse_equipment() -> io::Result<()> {
    use lycoris_assets::map_archive::PreparedMapArchive;
    use lycoris_engine::pad::{CIRCLE, CROSS, Ps2PadState, R1, RIGHT, SQUARE, TRIANGLE};
    use lycoris_engine::world::{audio::AudioRequestKind, game_mode::CampCursorPoint};
    let mut request = source_request()?;
    request.field_entry = Some(SeedSource::FreshR1);
    request.accuracy_preview = true;
    let source = lycoris_formats::source::open_source(
        &request.game_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let archive = PreparedMapArchive::load(source.as_ref(), 754, 128 * 1024 * 1024)?.unwrap();
    let map = crate::map_view::prepare(
        &archive,
        &crate::map_view::EnvironmentControls::default(),
        128 * 1024 * 1024,
    )?;
    let personal_page =
        crate::camp_personal_draw::CampPersonalPage::load(source.as_ref(), GameBuild::Usa)?;
    let menu_page = crate::camp_menu_draw::CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let item_page = crate::camp_items_draw::CampItemsPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    for entry in [TRIANGLE, R1] {
        let (mut session, _) = start_session(&request, || false)?;
        let mut pad = Ps2PadState::default();
        let mut frozen = None;
        let mut inventory = None;
        for tick in 0..650 {
            let held = match tick {
                180..=187 => entry,
                280..=287 | 340..=347 if entry == TRIANGLE => CROSS,
                380..=387 if entry == TRIANGLE => RIGHT,
                410..=417 | 440..=447 if entry == TRIANGLE => CROSS,
                460..=467 if entry == TRIANGLE => SQUARE,
                500..=507 | 530..=537 if entry == TRIANGLE => CIRCLE,
                570..=577 if entry == TRIANGLE => TRIANGLE,
                300..=307 if entry == R1 => R1,
                _ => 0,
            };
            pad.sample(true, held, [128; 4], [0; 12]);
            session.set_pad_state(pad);
            let outcome = session.run()?;
            if tick == 180 {
                assert!(outcome.audio.requests.iter().any(|record| matches!(
                    record.kind,
                    AudioRequestKind::SePlay {
                        bank: 0,
                        id: 5,
                        packed: 0x5000_0000,
                        ..
                    }
                )));
                println!(
                    "ACCEPT_OPEN entry={entry:#x} tick={tick} audio={:?}",
                    outcome.audio.requests
                );
            }
            if tick == 300 && entry == R1 {
                assert!(outcome.audio.requests.iter().any(|record| matches!(
                    record.kind,
                    AudioRequestKind::SePlay {
                        bank: 0,
                        id: 2,
                        packed: 0,
                        ..
                    }
                )));
            }
            let world = session.world();
            if tick == 180 || (tick > 180 && world.map.animation.halt != 0) {
                let pose = map
                    .map_pose_with_objects_for_day(
                        f64::from(world.map.world_clock.day_frame()),
                        world.map.animation.evaluated_frame(),
                        &world.map.object_animation.frames,
                    )?
                    .unwrap();
                let lamp = pose.matrices[134].as_ref().unwrap();
                let lamp = (lamp.base, lamp.world);
                if tick == 180 {
                    frozen = Some(lamp.clone());
                } else {
                    assert_eq!(
                        Some(&lamp),
                        frozen.as_ref(),
                        "lamp reset at entry {entry:#x}, tick {tick}"
                    );
                }
                if [180, 181, 240].contains(&tick) {
                    println!(
                        "ACCEPT_LAMP entry={entry:#x} tick={tick} frame={:?} matrix={lamp:?}",
                        world.map.animation.evaluated_frame()
                    );
                }
            }
            if entry == TRIANGLE {
                if tick == 400 {
                    inventory = Some(
                        session
                            .persistent_state()
                            .unwrap()
                            .people
                            .get(1)
                            .unwrap()
                            .inventory
                            .clone(),
                    );
                }
                if [430, 470, 510, 550].contains(&tick) {
                    let child = world.game_mode.menu.status_personal.unwrap();
                    if tick == 550 {
                        assert!(child.equipment.is_none());
                    } else {
                        let list = child.equipment.unwrap();
                        assert_eq!(list.kind, 1);
                        assert!(list.working);
                        assert_eq!(list.detail_bits.is_some(), tick == 470);
                        println!(
                            "ACCEPT_EQUIPMENT tick={tick} rows={:?}",
                            &list.rows[..usize::from(list.count)]
                        );
                        let cursor = crate::camp_personal_draw::point_cursor_object(
                            &personal_page,
                            &world.game_mode.menu,
                            CampCursorPoint::EquipmentRow(0),
                            lycoris_render::view::DisplayMode::SixteenNine,
                        )
                        .unwrap();
                        println!(
                            "ACCEPT_CURSOR tick={tick} object={cursor:?} target={:?}",
                            cursor.target()
                        );
                        assert_eq!(cursor.position, [98, -150]);
                        assert_eq!(cursor.target(), Some([98, -140]));
                        assert_eq!(cursor.size, [256, 15]);
                        let mut quads = Vec::new();
                        let mut images = Vec::new();
                        let mut notes = Vec::new();
                        crate::camp_personal_draw::draw(
                            &mut quads,
                            &mut images,
                            &personal_page,
                            &world.game_mode.menu,
                            world.game_mode.menu.personal_facts.as_ref().unwrap(),
                            lycoris_render::view::DisplayMode::SixteenNine,
                            &font,
                            None,
                            &mut notes,
                        )?;
                        assert!(
                            quads.iter().any(|quad| quad.priority == 906),
                            "equipped mark was lost during parent composition"
                        );
                        let list_plate = quads
                            .iter()
                            .find(|quad| quad.priority == 912)
                            .expect("equipment list plate missing");
                        println!("ACCEPT_LIST_PLATE tick={tick} rect={:?}", list_plate.rect);
                        let hand = quads
                            .iter()
                            .find(|quad| quad.priority == 913)
                            .expect("equipment scroll hand missing");
                        println!(
                            "ACCEPT_SCROLL_HAND tick={tick} rect={:?} state={:?}",
                            hand.rect, list.hand
                        );
                        assert_eq!(f32::from_bits(list.hand.x_bits), 0.0);
                        assert_eq!(f32::from_bits(list.hand.y_bits), 0.0);
                        // USA31E034..31E0F0 and source PAF140/364, in native
                        // coordinates: object2 x=-30,width256,scale1.25; alias107.
                        let wide = f64::from(lycoris_render::view::OVERLAY_WIDE_HORIZONTAL_SCALE);
                        let expected = [387.0 * wide, -178.0, 32.0 * wide, 38.0];
                        for (actual, expected) in hand.rect.iter().zip(expected) {
                            assert!(
                                (actual - expected).abs() < 0.01,
                                "hand placement {actual} != {expected}"
                            );
                        }
                        quads.clear();
                        crate::camp_items_draw::draw(
                            &mut quads,
                            &mut images,
                            &item_page,
                            &menu_page,
                            None,
                            &world.game_mode.menu,
                            lycoris_render::view::DisplayMode::SixteenNine,
                            &font,
                            None,
                            &mut notes,
                        )?;
                        if tick == 470 {
                            assert!(
                                notes.iter().any(|note| note.contains("shared-detail")),
                                "detail was not composed"
                            );
                            println!(
                                "ACCEPT_DETAIL_QUADS {:?}",
                                quads
                                    .iter()
                                    .take(12)
                                    .map(|q| (q.priority, q.rect))
                                    .collect::<Vec<_>>()
                            );
                        }
                    }
                    assert_eq!(
                        inventory.as_ref(),
                        Some(
                            &session
                                .persistent_state()
                                .unwrap()
                                .people
                                .get(1)
                                .unwrap()
                                .inventory
                        )
                    );
                }
            } else if tick == 360 {
                assert!(!world.game_mode.menu.active, "R1 did not return to field");
            }
            if tick == 640 {
                assert!(!world.game_mode.menu.active);
                assert_ne!(world.map.animation.halt, 8);
                assert!(world.map.animation.evaluated_frame().unwrap() > 180.0);
            }
        }
    }
    Ok(())
}

/// Source integration: seed a table-authored armor in inventory, then select it
/// and return to the field through eight-tick pad holds and real session Runs.
/// Inventory acquisition is outside this verification.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; seeded inventory and actual session pad flow"]
fn usa_camp_armor_source_asset_integration() -> io::Result<()> {
    use lycoris_engine::{
        inventory::ItemInfo,
        pad::{CROSS, DOWN, Ps2PadState, RIGHT, TRIANGLE},
    };
    use lycoris_formats::item_parameters::ItemParameters;
    let mut request = source_request()?;
    request.field_entry = Some(SeedSource::FreshR1);
    request.accuracy_preview = true;
    let (assets, _, _) = SourceAssets::open(&request.game_path)?;
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    let parameters = seed.ready().unwrap().resources.item_parameters.clone();
    let table = ItemParameters::parse(&parameters, 1024)?;
    let new_item = 339u16;
    assert_eq!(table.record(u32::from(new_item))?.kind(), 2);
    assert_eq!(table.record(u32::from(new_item))?.modeling_value(), 3);
    let person = seed.ready_mut().unwrap().state.people.get_mut(1).unwrap();
    let old_item = person
        .inventory
        .entries()
        .find(|i| i.equipped() && table.record(u32::from(i.item())).unwrap().kind() == 2)
        .unwrap()
        .item();
    let normal = person
        .inventory
        .second
        .iter()
        .position(|i| i.item() == 0)
        .unwrap();
    // Verification inventory only; loading, effects and attachment run through
    // the actual session owners, including their shared EngineRandom.
    person.inventory.second[normal] = ItemInfo([new_item as u8, (new_item >> 8) as u8, 1, 0]);
    request.session_seed = Some(seed);
    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = Ps2PadState::default();
    let mut phase = 0;
    let mut next = 480;
    let mut before = None;
    let mut old_children = Vec::new();
    let mut held_buttons = 0;
    let mut release_tick = 0;
    for tick in 0..1200 {
        let mut held = match tick {
            180 => TRIANGLE,
            280 | 340 => CROSS,
            380 => RIGHT,
            410 => DOWN,
            440 => CROSS,
            _ => 0,
        };
        if tick >= next {
            let world = session.world();
            let parent = world.actors.find(1, 0).unwrap();
            let live = world.actors.get(parent).unwrap();
            let list = world
                .game_mode
                .menu
                .status_personal
                .and_then(|p| p.equipment);
            match phase {
                0 => {
                    let list = list.expect("source armor list did not open through input");
                    if list.rows[usize::from(list.selected)].item == new_item {
                        before = Some((live.local_position(), live.floor));
                        old_children = world
                            .equipment_lists
                            .get(usize::from(parent.index))
                            .unwrap()
                            .elements()
                            .iter()
                            .flat_map(|e| e.models.iter().filter_map(|s| s.character))
                            .collect();
                        held = CROSS;
                        phase = 1;
                    } else {
                        held = DOWN;
                    }
                }
                1 if list.is_none() => {
                    assert_eq!(live.modelling_selector, Some(3));
                    assert_eq!(live.animation_slot(0), Some(0x403));
                    assert_eq!(live.animation_slot(1), Some(0x803));
                    assert!(!live.data_attached);
                    assert!(world.game_mode.equipment_return_pending);
                    for id in &old_children {
                        assert!(
                            world.actors.get(*id).is_none(),
                            "native armor detach releases old equipment children"
                        );
                    }
                    println!(
                        "ARMOR_ASSET_COMMIT tick={tick} item={new_item} selector={:?} slots={:?} attached={}",
                        live.modelling_selector, live.animation_sets, live.data_attached
                    );
                    held = TRIANGLE;
                    phase = 2;
                    next = tick + 120;
                }
                2 => {
                    assert!(!world.game_mode.menu.active);
                    assert!(!world.game_mode.equipment_return_pending);
                    assert!(live.data_attached);
                    assert_eq!(live.shared_model_load.unwrap() & 0x3ff, 0);
                    let (position, floor) = before.unwrap();
                    assert_eq!(live.local_position(), position);
                    assert_eq!(
                        (
                            live.floor.land_normal,
                            live.floor.land_event,
                            live.floor.land_camera,
                            live.floor.group
                        ),
                        (
                            floor.land_normal,
                            floor.land_event,
                            floor.land_camera,
                            floor.group
                        )
                    );
                    let inventory = &session
                        .persistent_state()
                        .unwrap()
                        .people
                        .get(1)
                        .unwrap()
                        .inventory;
                    assert!(
                        inventory
                            .entries()
                            .find(|i| i.item() == new_item)
                            .unwrap()
                            .equipped()
                    );
                    assert!(
                        !inventory
                            .entries()
                            .find(|i| i.item() == old_item)
                            .unwrap()
                            .equipped()
                    );
                    println!(
                        "ARMOR_ASSET_RETURN tick={tick} selector={:?} attached={} position={:?} before={position:?}",
                        live.modelling_selector,
                        live.data_attached,
                        live.local_position()
                    );
                    return Ok(());
                }
                _ => {}
            }
            if next <= tick {
                next = tick + 20;
            }
        }
        if held != 0 {
            held_buttons = held;
            release_tick = tick + 8;
        } else if tick < release_tick {
            held = held_buttons;
        }
        let sticks = if (140..150).contains(&tick) {
            [255, 128, 128, 128]
        } else {
            [128; 4]
        };
        pad.sample(true, held, sticks, [0; 12]);
        session.set_pad_state(pad);
        session.run().map_err(|e| {
            io::Error::other(format!("source armor tick={tick} phase={phase}: {e}"))
        })?;
    }
    Err(io::Error::other(format!(
        "source armor input timeout phase={phase}"
    )))
}

/// Savestate data supplies only inventory/model selection. All subsequent
/// list navigation, commits, exit and reopen go through live pad/session Runs.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and LYCORIS_APP_REFERENCES equipment/personal.bin"]
fn usa_camp_reference_inventory_playback() -> io::Result<()> {
    reference_equipment_playback(false)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and LYCORIS_APP_REFERENCES equipment/personal.bin"]
fn usa_camp_reference_effect_equipment_playback() -> io::Result<()> {
    reference_equipment_playback(true)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; generated inventory verifies speed equipment through pad input"]
fn usa_camp_speed_equipment_playback() -> io::Result<()> {
    field_effect_equipment_playback(FieldEquipmentCheck::Speed)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; generated inventory verifies day/night equipment through pad input"]
fn usa_camp_time_equipment_playback() -> io::Result<()> {
    field_effect_equipment_playback(FieldEquipmentCheck::Time)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; generated inventory and HP verify walking regeneration through pad input"]
fn usa_camp_walking_equipment_playback() -> io::Result<()> {
    field_effect_equipment_playback(FieldEquipmentCheck::Walking)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; generated party/inventory/clock verifies persistent form equipment through input"]
fn usa_camp_form_equipment_playback() -> io::Result<()> {
    use lycoris_engine::pad::{CROSS, DOWN, Ps2PadState, RIGHT, TRIANGLE};
    let mut request = source_request()?;
    request.field_entry = Some(SeedSource::FreshR1);
    request.accuracy_preview = true;
    request.current_character = 45;
    let (assets, _, _) = SourceAssets::open(&request.game_path)?;
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    let parameters = seed.ready().unwrap().resources.item_parameters.clone();
    let table = lycoris_formats::item_parameters::ItemParameters::parse(&parameters, 1024)?;
    assert_eq!(
        (
            table.record(234)?.special_effect(),
            table.record(234)?.effect_parameter()
        ),
        (0x2082, 0)
    );
    let state = &mut seed.ready_mut().unwrap().state;
    state.config.set_party([45, 0, 0, 0, 0]);
    state.config.set_current_character(45);
    let person = state.people.get_mut(45).unwrap();
    // Keep the source skill/rank: field C064 ownership is part of this replay.
    let native_skill = [person.prefix()[0x58], person.prefix()[0x59]];
    assert_ne!(native_skill[1], 0);
    for item in [81, 234, 383, 547] {
        person.inventory.set_possession_item(&table, item, 1)?;
    }
    for i in 0..person.inventory.entries().count() {
        let entry = person.inventory.get_mut(i as u32).unwrap();
        if entry.item() == 234 {
            entry.0[3] &= !1;
        }
        if entry.item() == 81 {
            entry.0[3] |= 1;
        }
    }
    person.set_armor_model(3);
    let mut clock = state.config.world_clock();
    clock.counters = [0x3b5380 - 240 * 60, 0];
    clock.selected = 0;
    clock.enabled = true;
    clock.running = [true, false];
    state.config.set_world_clock(clock);
    request.session_seed = Some(seed);
    let (mut session, _) = start_session(&request, || false)?;
    let skill = session
        .world()
        .special_effects
        .as_ref()
        .unwrap()
        .for_character(45, 0)
        .unwrap()
        .elements
        .iter()
        .find(|e| e.id == 0xc064)
        .expect("native character45 skill must remain installed")
        .clone();
    assert_eq!(skill.runtime, [skill.value, 3]);
    println!("FORM_NATIVE_SKILL source={native_skill:?} record={skill:?}");

    let source = lycoris_formats::source::open_source(
        &request.game_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )
    .map_err(|e| io::Error::other(e.to_string()))?;
    let page = crate::camp_personal_draw::CampPersonalPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let encoded_name = |codes: &[u16]| {
        let mut bytes = [0u8; 32];
        for (target, code) in bytes.chunks_exact_mut(2).zip(codes) {
            target.copy_from_slice(&font.glyph_for_shift_jis(*code).unwrap().to_le_bytes());
        }
        bytes
    };
    let cornelia = encoded_name(&[
        0x6282, 0x8f82, 0x9282, 0x8e82, 0x8582, 0x8c82, 0x8982, 0x8182,
    ]);
    let rachel = encoded_name(&[0x7182, 0x8182, 0x8382, 0x8882, 0x8582, 0x8c82]);
    let mut pad = Ps2PadState::default();
    let mut held = 0;
    let mut release = 0;
    let mut phase = 0;
    let mut next = 500;
    let mut saved = None;
    let mut checkpoint = None;
    for tick in 0..2000 {
        if tick == release {
            held = 0;
        }
        let initial = match tick {
            180 => TRIANGLE,
            280 | 340 | 470 => CROSS,
            430 => RIGHT,
            _ => 0,
        };
        if initial != 0 {
            held = initial;
            release = tick + 8;
        }
        if tick >= next {
            let world = session.world();
            let personal = world.game_mode.menu.status_personal;
            let list = personal.and_then(|p| p.equipment);
            let mut press = 0;
            match phase {
                0 => {
                    assert_eq!(personal.unwrap().character, 45);
                    let list = list.expect("form weapon list must open");
                    assert_eq!(
                        list.kind, 1,
                        "form verification requires the weapon row: {list:?}"
                    );
                    let target = list.rows[..usize::from(list.count)]
                        .iter()
                        .position(|r| r.item == 234)
                        .expect("form weapon must be listed")
                        as u8;
                    if saved.is_none() {
                        saved = Some(
                            world
                                .actors
                                .get(world.actors.find(45, 0).unwrap())
                                .unwrap()
                                .local_position(),
                        );
                    }
                    if list.selected != target {
                        press = DOWN;
                    } else {
                        let mut quads = Vec::new();
                        let mut images = Vec::new();
                        let mut notes = Vec::new();
                        crate::camp_personal_draw::draw(
                            &mut quads,
                            &mut images,
                            &page,
                            &world.game_mode.menu,
                            world.game_mode.menu.personal_facts.as_ref().unwrap(),
                            lycoris_render::view::DisplayMode::SixteenNine,
                            &font,
                            None,
                            &mut notes,
                        )?;
                        assert!(!quads.is_empty());
                        let archive = lycoris_formats::paf::read_archive(
                            source.as_ref(),
                            5,
                            64 * 1024 * 1024,
                        )?
                        .unwrap();
                        let limits = lycoris_formats::paf::Limits::default();
                        let mut plate = archive.member(140, &limits)?.unwrap();
                        let entry = archive.member(142, &limits)?.unwrap();
                        crate::item_window_draw::replay_paf_animation(
                            &mut plate,
                            &entry,
                            list.clock(),
                        );
                        let primitive =
                            &plate.evaluate(0.0, [0, 0]).primitives[22 + usize::from(list.row())];
                        let pos = primitive.position.unwrap();
                        let size = primitive.size.unwrap();
                        let scale = primitive.scale.unwrap_or([1.; 2]);
                        let expected = [
                            pos[0] + archive.kods()?.raw(140, true)? as i16,
                            pos[1] + (size[1] as f32 * scale[1]).round() as i16 - 5,
                        ];
                        let actual = crate::camp_personal_draw::point_cursor_object(
                            &page,
                            &world.game_mode.menu,
                            world.game_mode.menu.cursor_point().unwrap(),
                            lycoris_render::view::DisplayMode::SixteenNine,
                        )
                        .unwrap()
                        .target()
                        .expect("source cursor target is finite");
                        assert_eq!(actual, expected);
                        println!(
                            "FORM_PLACEMENT expected={expected:?} actual={actual:?} error=[0,0]"
                        );
                        assert_eq!(
                            session
                                .persistent_state()
                                .unwrap()
                                .people
                                .get(45)
                                .unwrap()
                                .armor_model(),
                            3,
                            "preview must not run controller"
                        );
                        press = CROSS;
                        phase = 1;
                    }
                }
                1 if list.is_none() => {
                    let state = session.persistent_state().unwrap();
                    let p = state.people.get(45).unwrap();
                    assert_eq!(p.armor_model(), 1);
                    assert!(p.inventory.search(383, 0).unwrap().1.equipped());
                    assert_eq!(&p.prefix()[0x2c..0x4c], &cornelia);
                    assert!(
                        world
                            .special_effects
                            .as_ref()
                            .unwrap()
                            .for_character(45, 0)
                            .unwrap()
                            .contains(0x2082, 0xffff)
                    );
                    println!(
                        "FORM_DAY tick={tick} model={} name={:?} armor383=true",
                        p.armor_model(),
                        &p.prefix()[0x2c..0x4c]
                    );
                    checkpoint = Some((
                        session.tick(),
                        session.last_digest().to_owned(),
                        state.clone(),
                        world.special_effects.clone(),
                    ));
                    press = TRIANGLE;
                    phase = 2;
                    next = tick + 160;
                }
                2 => {
                    assert!(!world.game_mode.menu.active);
                    let live = world.actors.get(world.actors.find(45, 0).unwrap()).unwrap();
                    assert_eq!(Some(live.local_position()), saved);
                    assert!(world.map.world_clock.current() >= 0x3b5380);
                    let p = session.persistent_state().unwrap().people.get(45).unwrap();
                    assert_eq!(p.armor_model(), 3);
                    assert!(p.inventory.search(547, 0).unwrap().1.equipped());
                    assert_eq!(&p.prefix()[0x2c..0x4c], &rachel);
                    assert_eq!([p.prefix()[0x58], p.prefix()[0x59]], native_skill);
                    assert!(
                        world
                            .special_effects
                            .as_ref()
                            .unwrap()
                            .for_character(45, 0)
                            .unwrap()
                            .elements
                            .contains(&skill)
                    );
                    println!(
                        "FORM_NIGHT_RETURN tick={tick} model=3 position={:?} armor547=true name={:?}",
                        live.local_position(),
                        &p.prefix()[0x2c..0x4c]
                    );
                    let (at, digest, state, effects) = checkpoint.take().unwrap();
                    session.seek(at, |_| false)?;
                    assert_eq!(session.last_digest(), digest);
                    assert_eq!(session.persistent_state().unwrap(), &state);
                    assert_eq!(session.world().special_effects, effects);
                    println!("FORM_RESTORE tick={} digest={digest} exact=true", at.0);
                    return Ok(());
                }
                _ => {}
            }
            if press != 0 {
                held = press;
                release = tick + 8;
            }
            if next <= tick {
                next = tick + 20;
            }
        }
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        session.run()?;
    }
    Err(io::Error::other("form input flow did not complete"))
}

#[derive(Clone, Copy)]
enum FieldEquipmentCheck {
    Speed,
    Time,
    Walking,
    Hunter,
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; generated inventory verifies hunter equipment through pad input"]
fn usa_camp_hunter_equipment_playback() -> io::Result<()> {
    field_effect_equipment_playback(FieldEquipmentCheck::Hunter)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; actual pad flow and ordinary save cycles"]
fn usa_camp_normal_save_effect_playback() -> io::Result<()> {
    field_effect_equipment_playback_with_save(FieldEquipmentCheck::Speed, true, false)
}

fn field_effect_equipment_playback(case: FieldEquipmentCheck) -> io::Result<()> {
    field_effect_equipment_playback_with_save(case, false, false)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; saved status8 and actual equipment pad flow"]
fn usa_camp_status_save_playback() -> io::Result<()> {
    field_effect_equipment_playback_with_save(FieldEquipmentCheck::Speed, true, true)
}

fn field_effect_equipment_playback_with_save(
    case: FieldEquipmentCheck,
    save_cycles: bool,
    status_check: bool,
) -> io::Result<()> {
    field_effect_equipment_playback_with_skill(case, save_cycles, status_check, None)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; all-stat skill, measured pad flow and ordinary saves"]
fn usa_camp_all_stat_skill_save_playback() -> io::Result<()> {
    field_effect_equipment_playback_with_skill(
        FieldEquipmentCheck::Speed,
        true,
        false,
        Some((39, 0xc081, 10)),
    )
}
#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; day skill, measured pad flow and ordinary saves"]
fn usa_camp_day_skill_save_playback() -> io::Result<()> {
    field_effect_equipment_playback_with_skill(
        FieldEquipmentCheck::Speed,
        true,
        false,
        Some((36, 0xc023, 5)),
    )
}
#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; night skill, measured pad flow and ordinary saves"]
fn usa_camp_night_skill_save_playback() -> io::Result<()> {
    field_effect_equipment_playback_with_skill(
        FieldEquipmentCheck::Speed,
        true,
        false,
        Some((37, 0xc024, 5)),
    )
}

fn field_effect_equipment_playback_with_skill(
    case: FieldEquipmentCheck,
    save_cycles: bool,
    status_check: bool,
    skill: Option<(u8, u32, u32)>,
) -> io::Result<()> {
    let time_effect = matches!(case, FieldEquipmentCheck::Time);
    let walking_effect = matches!(case, FieldEquipmentCheck::Walking);
    let hunter_effect = matches!(case, FieldEquipmentCheck::Hunter);
    use lycoris_engine::pad::{CROSS, DOWN, Ps2PadState, RIGHT, TRIANGLE};
    use lycoris_formats::item_parameters::ItemParameters;
    let mut request = source_request()?;
    request.field_entry = Some(SeedSource::FreshR1);
    request.accuracy_preview = true;
    let (assets, _, _) = SourceAssets::open(&request.game_path)?;
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    if status_check {
        seed.ready_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap()
            .prefix_mut()[0x54] = 8;
    }
    if let Some((number, _, _)) = skill {
        let state = &mut seed.ready_mut().unwrap().state;
        let p = state.people.get_mut(1).unwrap();
        p.prefix_mut()[0x58] = number;
        p.prefix_mut()[0x59] = 1;
        let mut clock = state.config.world_clock();
        clock.counters = [0x13c680, 0];
        clock.selected = 0;
        clock.enabled = false;
        clock.running = [false, false];
        state.config.set_world_clock(clock);
    }
    let parameters = seed.ready().unwrap().resources.item_parameters.clone();
    let table = ItemParameters::parse(&parameters, 1024)?;
    // Generated verification inventory, not an acquisition or saved-effect seed.
    for (item, amount) in if hunter_effect {
        [(649, 0), (584, 2)]
    } else if walking_effect {
        [(634, 60f32.to_bits()), (584, 2)]
    } else if time_effect {
        [(638, 15), (639, 15)]
    } else {
        [(622, 30), (623, 20)]
    } {
        assert_eq!(
            table.record(item)?.special_effect(),
            if hunter_effect {
                if item == 649 { 0x2077 } else { 0x201c }
            } else if walking_effect {
                if item == 634 { 0x2078 } else { 0x201c }
            } else if time_effect {
                if item == 638 { 0x2023 } else { 0x2024 }
            } else {
                0x2039
            }
        );
        assert_eq!(table.record(item)?.effect_parameter(), amount);
        seed.ready_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap()
            .inventory
            .set_possession_item(&table, item, 1)?;
    }
    if time_effect {
        let mut clock = seed.ready().unwrap().state.config.world_clock();
        clock.counters = [0x3b5380 - 240 * 60, 0];
        clock.selected = 0;
        clock.enabled = true;
        clock.running = [true, false];
        seed.ready_mut()
            .unwrap()
            .state
            .config
            .set_world_clock(clock);
    }
    if walking_effect {
        seed.ready_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap()
            .prefix_mut()[0..4]
            .copy_from_slice(&50i32.to_le_bytes());
    }
    request.session_seed = Some(seed);
    let (mut session, _) = start_session(&request, || false)?;
    if let Some((number, id, value)) = skill {
        let record = session
            .world()
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(1, 0)
            .unwrap()
            .elements
            .iter()
            .find(|e| e.id == id)
            .unwrap();
        assert_eq!(record.value, value);
        let amount = if id == 0xc024 { 0 } else { value as i16 };
        let p = session
            .persistent_state()
            .unwrap()
            .people
            .get(1)
            .unwrap()
            .prefix();
        let actual =
            [0x16, 0x1a, 0x1e, 0x22].map(|o| i16::from_le_bytes(p[o..o + 2].try_into().unwrap()));
        assert_eq!(actual, [amount, amount, amount + 2, amount + 5]);
        assert_eq!(
            i32::from_le_bytes(p[8..12].try_into().unwrap()),
            if id == 0xc081 { 10 } else { 0 }
        );
        println!("AUTHORED_SKILL number={number} id={id:x} value={value} bonuses={actual:?}");
    }

    let source = lycoris_formats::source::open_source(
        &request.game_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )
    .map_err(|e| io::Error::other(e.to_string()))?;
    let page = crate::camp_personal_draw::CampPersonalPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut pad = Ps2PadState::default();
    let mut phase = 0;
    let mut next = 470;
    let mut target = 0;
    let mut swap = 0usize;
    let mut saved_position = None;
    let mut checkpoint = None;
    let mut movement = None;
    let mut held = 0;
    let mut release = 0;
    let mut movement_start = 0;
    let mut walking_start = None;
    let hp = |state: &lycoris_engine::game_state::PersistentGameState| {
        i32::from_le_bytes(
            state.people.get(1).unwrap().prefix()[0..4]
                .try_into()
                .unwrap(),
        )
    };
    let mut base_bonuses = None;
    let bonuses = |state: &lycoris_engine::game_state::PersistentGameState| {
        let p = state.people.get(1).unwrap().prefix();
        [0x16, 0x1a, 0x1e, 0x22].map(|o| i16::from_le_bytes([p[o], p[o + 1]]) as i32)
    };
    for tick in 0..2500 {
        if tick == release {
            held = 0;
        }
        let initial = match tick {
            180 => TRIANGLE,
            280 | 340 | 450 => CROSS,
            380 => RIGHT,
            410 | 430 => DOWN,
            _ => 0,
        };
        if initial != 0 {
            held = initial;
            release = tick + 8;
        }
        if tick >= next {
            let world = session.world();
            let list = world
                .game_mode
                .menu
                .status_personal
                .and_then(|p| p.equipment);
            let mut press = 0;
            match phase {
                0 => {
                    let list = list.expect("speed accessory list did not open");
                    let item = if hunter_effect {
                        [649, 584, 649][swap]
                    } else if walking_effect {
                        [634, 584, 634][swap]
                    } else if time_effect {
                        [638, 639, 638][swap]
                    } else {
                        [622, 623, 622][swap]
                    };
                    target = list.rows[..usize::from(list.count)]
                        .iter()
                        .position(|r| r.item == item && !r.equipped)
                        .expect("speed accessory missing") as u8;
                    assert_eq!(
                        list.rows[usize::from(target)].delta,
                        Some(if walking_effect || hunter_effect {
                            [0, 0, 0, if swap == 1 { 2 } else { -2 }, 0]
                        } else if time_effect {
                            [
                                [0, 15, 15, 13, 15],
                                [0, -15, -15, -15, -15],
                                [0, 15, 15, 15, 15],
                            ][swap]
                        } else if swap == 0 && !status_check {
                            [0, 0, 0, -2, 0]
                        } else {
                            [0; 5]
                        })
                    );
                    assert_eq!(
                        session
                            .persistent_state()
                            .unwrap()
                            .config
                            .hero_speed_setting(),
                        if time_effect || walking_effect || hunter_effect {
                            0
                        } else {
                            [0, 150, 140][swap]
                        }
                    );
                    if hunter_effect {
                        assert_eq!(
                            world.special_effects.as_ref().unwrap().hunter_count,
                            [0, 1, 0][swap],
                            "preview must not mutate count"
                        );
                        assert_eq!(
                            session.interpreter().flags.get(914),
                            swap == 1,
                            "preview must not mutate live flag"
                        );
                    }
                    if saved_position.is_none() {
                        base_bonuses = Some(bonuses(session.persistent_state().unwrap()));
                        saved_position = Some(
                            world
                                .actors
                                .get(world.actors.find(1, 0).unwrap())
                                .unwrap()
                                .local_position(),
                        );
                    }
                    // Compare composed cursor-line geometry against the USA PAF
                    // target after selection below; previews must not affect speed.
                    phase = 1;
                }
                1 => {
                    if list.unwrap().selected == target {
                        phase = 2;
                    } else {
                        press = DOWN;
                    }
                }
                2 => {
                    let list = list.unwrap();
                    let mut quads = Vec::new();
                    let mut images = Vec::new();
                    let mut notes = Vec::new();
                    crate::camp_personal_draw::draw(
                        &mut quads,
                        &mut images,
                        &page,
                        &world.game_mode.menu,
                        world.game_mode.menu.personal_facts.as_ref().unwrap(),
                        lycoris_render::view::DisplayMode::SixteenNine,
                        &font,
                        None,
                        &mut notes,
                    )?;
                    assert!(!quads.is_empty());
                    let archive =
                        lycoris_formats::paf::read_archive(source.as_ref(), 5, 64 * 1024 * 1024)?
                            .unwrap();
                    let limits = lycoris_formats::paf::Limits::default();
                    let mut plate = archive.member(140, &limits)?.unwrap();
                    let entry = archive.member(142, &limits)?.unwrap();
                    crate::item_window_draw::replay_paf_animation(&mut plate, &entry, list.clock());
                    let primitive =
                        &plate.evaluate(0.0, [0, 0]).primitives[22 + usize::from(list.row())];
                    let alias = archive.kods()?.raw(140, true)? as i16;
                    let position = primitive.position.unwrap();
                    let size = primitive.size.unwrap();
                    let scale = primitive.scale.unwrap_or([1.0; 2]);
                    let expected = [
                        position[0] + alias,
                        position[1] + (size[1] as f32 * scale[1]).round() as i16 - 5,
                    ];
                    let actual = crate::camp_personal_draw::point_cursor_object(
                        &page,
                        &world.game_mode.menu,
                        world.game_mode.menu.cursor_point().unwrap(),
                        lycoris_render::view::DisplayMode::SixteenNine,
                    )
                    .unwrap()
                    .target()
                    .expect("source cursor target is finite");
                    assert_eq!(actual, expected);
                    println!(
                        "SPEED_PLACEMENT source_target={expected:?} live_target={actual:?} error=[0,0]"
                    );
                    println!(
                        "SPEED_LIST item={} selected={} top={} cursor={:?} speed={} quads={}",
                        list.rows[usize::from(target)].item,
                        list.selected,
                        list.top,
                        world.game_mode.menu.cursor_point(),
                        session
                            .persistent_state()
                            .unwrap()
                            .config
                            .hero_speed_setting(),
                        quads.len()
                    );
                    press = CROSS;
                    phase = 3;
                }
                3 if list.is_none() => {
                    let state = session.persistent_state().unwrap();
                    if time_effect {
                        let base = base_bonuses.unwrap();
                        let amount = [15, 0, 15][swap];
                        assert_eq!(
                            bonuses(state),
                            [
                                base[0] + amount,
                                base[1] + amount,
                                base[2] - 2 + amount,
                                base[3] + amount
                            ]
                        );
                        println!(
                            "TIME_COMMIT swap={swap} clock={} bonuses={:?}",
                            world.map.world_clock.current(),
                            bonuses(state)
                        );
                    }
                    assert_eq!(
                        state.config.hero_speed_setting(),
                        if time_effect || walking_effect || hunter_effect {
                            0
                        } else {
                            [150, 140, 150][swap]
                        }
                    );
                    assert_eq!(
                        state.global_values[52],
                        if time_effect || walking_effect || hunter_effect {
                            0
                        } else {
                            [150, 140, 150][swap] as u32
                        }
                    );
                    assert_eq!(
                        session.interpreter().values.global[52],
                        state.global_values[52]
                    );
                    let effects = world
                        .special_effects
                        .as_ref()
                        .unwrap()
                        .for_character(1, 0)
                        .unwrap();
                    assert_eq!(
                        effects
                            .elements
                            .iter()
                            .filter(|e| if hunter_effect {
                                e.id == [0x2077, 0x201c, 0x2077][swap]
                            } else if walking_effect {
                                e.id == [0x2078, 0x201c, 0x2078][swap]
                            } else if time_effect {
                                e.id == [0x2023, 0x2024, 0x2023][swap]
                            } else {
                                e.id == 0x2039
                            })
                            .map(|e| e.value)
                            .collect::<Vec<_>>(),
                        vec![if hunter_effect {
                            [0, 2, 0][swap]
                        } else if walking_effect {
                            [60f32.to_bits(), 2, 60f32.to_bits()][swap]
                        } else if time_effect {
                            15
                        } else {
                            [30, 20, 30][swap]
                        }]
                    );
                    if hunter_effect {
                        let count = world.special_effects.as_ref().unwrap().hunter_count;
                        assert_eq!(count, [1, 0, 1][swap]);
                        assert_eq!(session.interpreter().flags.get(914), swap != 1);
                        assert_eq!(state.flags.get(914), swap != 1);
                        println!(
                            "HUNTER_COMMIT swap={swap} count={count} flag914={}",
                            state.flags.get(914)
                        );
                    }
                    println!(
                        "SPEED_COMMIT swap={swap} setting={}",
                        state.config.hero_speed_setting()
                    );
                    swap += 1;
                    if swap < 3 {
                        press = CROSS;
                        phase = 0;
                    } else {
                        checkpoint = Some((
                            session.tick(),
                            session.last_digest().to_owned(),
                            state.clone(),
                            world.special_effects.clone(),
                        ));
                        press = TRIANGLE;
                        phase = 4;
                        next = tick + 120;
                    }
                }
                4 => {
                    assert!(!world.game_mode.menu.active);
                    let live = world.actors.get(world.actors.find(1, 0).unwrap()).unwrap();
                    assert_eq!(Some(live.local_position()), saved_position);
                    println!(
                        "SPEED_RETURN tick={tick} position={:?} exact=true",
                        live.local_position()
                    );
                    if save_cycles {
                        return verify_equipment_save_cycles(&request, session);
                    }
                    if time_effect {
                        let clock = world.map.world_clock.current();
                        assert!(
                            clock >= 0x3b5380,
                            "field input flow must cross dusk: {clock}"
                        );
                        let base = base_bonuses.unwrap();
                        assert_eq!(
                            bonuses(session.persistent_state().unwrap()),
                            [base[0], base[1], base[2] - 2, base[3]]
                        );
                        println!(
                            "TIME_DUSK clock={clock} bonuses={:?}",
                            bonuses(session.persistent_state().unwrap())
                        );
                        let (at, digest, state, effects) = checkpoint.take().unwrap();
                        session.seek(at, |_| false)?;
                        assert_eq!(session.last_digest(), digest);
                        assert_eq!(session.persistent_state().unwrap(), &state);
                        assert_eq!(session.world().special_effects, effects);
                        println!(
                            "TIME_RESTORE tick={} digest={digest} exact_state_and_effects=true",
                            at.0
                        );
                        return Ok(());
                    }
                    if hunter_effect {
                        assert_eq!(world.special_effects.as_ref().unwrap().hunter_count, 1);
                        assert!(session.interpreter().flags.get(914));
                        let (at, digest, state, effects) = checkpoint.take().unwrap();
                        session.seek(at, |_| false)?;
                        assert_eq!(session.last_digest(), digest);
                        assert_eq!(session.persistent_state().unwrap(), &state);
                        assert_eq!(session.world().special_effects, effects);
                        assert!(session.interpreter().flags.get(914));
                        println!(
                            "HUNTER_RESTORE tick={} digest={digest} exact_state_effects_flag=true",
                            at.0
                        );
                        return Ok(());
                    }
                    walking_start = Some((
                        live.walking_distance,
                        hp(session.persistent_state().unwrap()),
                    ));
                    movement = Some(live.local_position());
                    movement_start = tick;
                    phase = 5;
                    next = tick + 24;
                }
                5 => {
                    let live = world.actors.get(world.actors.find(1, 0).unwrap()).unwrap();
                    let position = live.local_position();
                    let before = movement.unwrap();
                    let distance =
                        ((position.x - before.x).powi(2) + (position.z - before.z).powi(2)).sqrt();
                    println!(
                        "SPEED_MOVEMENT ticks=24 before={before:?} after={position:?} distance={distance} rate={}",
                        live.anim.play_speed()
                    );
                    assert!(distance > 0.0, "input must produce measured field movement");
                    assert!(
                        (live.anim.play_speed() - if walking_effect { 1.2 } else { 1.5 }).abs()
                            < 0.00001
                    );
                    if walking_effect {
                        let (before_counter, before_hp) = walking_start.unwrap();
                        let after_hp = hp(session.persistent_state().unwrap());
                        println!(
                            "WALK_HEAL counter_before={before_counter} counter_after={} hp_before={before_hp} hp_after={after_hp}",
                            live.walking_distance
                        );
                        assert!(live.walking_distance > before_counter + 60.0);
                        assert!(after_hp > before_hp && after_hp <= 89);
                    }
                    let (at, digest, state, effects) = checkpoint.take().unwrap();
                    session.seek(at, |_| false)?;
                    assert_eq!(session.last_digest(), digest);
                    assert_eq!(session.persistent_state().unwrap(), &state);
                    assert_eq!(session.world().special_effects, effects);
                    println!(
                        "SPEED_RESTORE tick={} digest={digest} exact_state_and_effects=true",
                        at.0
                    );
                    return Ok(());
                }
                _ => {}
            }
            if press != 0 {
                held = press;
                release = tick + 8;
            }
            if next <= tick {
                next = tick + 20;
            }
        }
        let analog = if phase == 5 && tick < movement_start + 24 {
            [255, 128, 128, 128]
        } else {
            [128; 4]
        };
        pad.sample(true, held, analog, [0; 12]);
        session.set_pad_state(pad);
        let before_distance = session
            .world()
            .actors
            .find(1, 0)
            .and_then(|id| session.world().actors.get(id))
            .map(|a| a.walking_distance);
        session.run()?;
        if walking_effect && phase == 5 {
            let effect = session
                .world()
                .special_effects
                .as_ref()
                .unwrap()
                .for_character(1, 0)
                .unwrap()
                .elements
                .iter()
                .find(|e| e.id == 0x2078)
                .unwrap();
            assert_eq!(
                effect.runtime[0],
                before_distance.unwrap().to_bits(),
                "effect must read the previous actor phase's counter"
            );
        }
    }
    Err(io::Error::other(format!(
        "speed input replay did not complete, phase={phase}"
    )))
}

fn verify_equipment_save_cycles(
    request: &PlayRequest,
    mut session: lycoris_engine::session::PlaybackSession,
) -> io::Result<()> {
    use lycoris_engine::pad::{CIRCLE, CROSS, Ps2PadState, RIGHT, TRIANGLE};
    let expected = session
        .persistent_state()
        .unwrap()
        .people
        .get(1)
        .unwrap()
        .clone();
    let speed = session.persistent_state().unwrap().global_values[52];
    assert_eq!(speed, 150);
    let effects = |session: &lycoris_engine::session::PlaybackSession| {
        let mut records = session
            .world()
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(1, 0)
            .unwrap()
            .elements
            .iter()
            .filter(|e| e.id != 0)
            .map(|e| (e.id, e.value))
            .collect::<Vec<_>>();
        records.sort_unstable();
        records
    };
    let expected_effects = effects(&session);
    if expected.prefix()[0x54] == 8 {
        assert_eq!(
            i16::from_le_bytes(expected.prefix()[0x1e..0x20].try_into().unwrap()),
            -9990
        );
        assert_eq!(
            i16::from_le_bytes(expected.prefix()[0x22..0x24].try_into().unwrap()),
            8 - 9990
        );
        println!("STATUS_SAVE status8 EVA_bonus=-9990 Luck_bonus=-9982");
    }
    let source = lycoris_formats::source::open_source(
        &request.game_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )
    .map_err(|e| io::Error::other(e.to_string()))?;
    let page = crate::camp_personal_draw::CampPersonalPage::load(source.as_ref(), GameBuild::Usa)?;
    static NEXT_SAVE_REPLAY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "lycoris-p24-save-{}-{}-{}",
        std::process::id(),
        session.tick().0,
        NEXT_SAVE_REPLAY.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let store = SaveStore::new(&directory);
    for cycle in 0..3 {
        let saved = session.world().capture_normal_save()?;
        assert_eq!(
            session.persistent_state().unwrap().people.get(1).unwrap(),
            &expected
        );
        assert_eq!(saved.state.global_values[52], 0);
        assert_eq!(
            &saved.state.people.get(1).unwrap().prefix()[0..4],
            &expected.prefix()[0..4]
        );
        for offset in [0x16, 0x1a, 0x1e, 0x22] {
            assert_eq!(
                &saved.state.people.get(1).unwrap().prefix()[offset..offset + 2],
                &[0; 2]
            );
        }
        assert_eq!(
            store.save(
                cycle,
                saved.build,
                &saved.state,
                saved.playtime,
                SaveDecision::SaveIfEmpty
            )?,
            SaveOutcome::Saved
        );
        let mut loaded = store.load(cycle)?;
        if cycle == 0 {
            // Model old host saves that serialized live bonuses: compatibility
            // normalization must rebuild once, without mutating the input.
            *loaded.state.people.get_mut(1).unwrap() = expected.clone();
            loaded.state.set_hero_speed_setting(speed as i32);
        }
        let legacy = loaded.clone();
        let (assets, _, _) = SourceAssets::open(&request.game_path)?;
        let seed = assets
            .session_initializer_assets()?
            .from_normal_save(&loaded)?;
        assert_eq!(loaded, legacy);
        assert_eq!(
            seed.ready().unwrap().provenance.source,
            SeedSource::NormalSave
        );
        let mut resumed = request.clone();
        resumed.field_entry = Some(SeedSource::NormalSave);
        resumed.session_seed = Some(seed);
        resumed.normal_playtime = Some(saved.playtime);
        (session, _) = start_session(&resumed, || false)?;
        assert_eq!(
            session.persistent_state().unwrap().people.get(1).unwrap(),
            &expected
        );
        assert_eq!(effects(&session), expected_effects);
        let mut expected_order = vec![(0x2071, 5), (0x2039, 30)];
        if expected.prefix()[0x54] != 0 {
            expected_order.push((
                0x9000 | u32::from(expected.prefix()[0x54]),
                (-1f32).to_bits(),
            ));
        }
        expected_order.extend(
            expected_effects
                .iter()
                .copied()
                .filter(|(id, _)| id >> 12 == 12),
        );
        assert_eq!(
            session
                .world()
                .special_effects
                .as_ref()
                .unwrap()
                .for_character(1, 0)
                .unwrap()
                .elements
                .iter()
                .map(|e| (e.id, e.value))
                .collect::<Vec<_>>(),
            expected_order,
            "USA restore installs inventory, status, then skill"
        );
        assert_eq!(session.interpreter().values.global[52], speed);
        let mut pad = Ps2PadState::default();
        let mut held = 0;
        for tick in 0..700 {
            if matches!(tick, 188 | 288 | 348 | 388 | 418 | 508 | 558) {
                held = 0;
            }
            match tick {
                180 => held = TRIANGLE,
                280 | 340 | 410 => held = CROSS,
                380 => held = RIGHT,
                500 => held = CIRCLE,
                550 => held = TRIANGLE,
                _ => {}
            }
            pad.sample(true, held, [128; 4], [0; 12]);
            session.set_pad_state(pad);
            session.run()?;
            if tick == 450 {
                let menu = &session.world().game_mode.menu;
                let list = menu
                    .status_personal
                    .and_then(|p| p.equipment)
                    .expect("Continue equipment list must open");
                let archive =
                    lycoris_formats::paf::read_archive(source.as_ref(), 5, 64 * 1024 * 1024)?
                        .unwrap();
                let limits = lycoris_formats::paf::Limits::default();
                let mut plate = archive.member(140, &limits)?.unwrap();
                let entry = archive.member(142, &limits)?.unwrap();
                crate::item_window_draw::replay_paf_animation(&mut plate, &entry, list.clock());
                let primitive =
                    &plate.evaluate(0.0, [0, 0]).primitives[22 + usize::from(list.row())];
                let alias = archive.kods()?.raw(140, true)? as i16;
                let position = primitive.position.unwrap();
                let size = primitive.size.unwrap();
                let scale = primitive.scale.unwrap_or([1.0; 2]);
                let target = [
                    position[0] + alias,
                    position[1] + (size[1] as f32 * scale[1]).round() as i16 - 5,
                ];
                let actual = crate::camp_personal_draw::point_cursor_object(
                    &page,
                    menu,
                    menu.cursor_point().unwrap(),
                    lycoris_render::view::DisplayMode::SixteenNine,
                )
                .unwrap()
                .target()
                .expect("source cursor target is finite");
                assert_eq!(actual, target);
                println!(
                    "SAVE_PLACEMENT cycle={cycle} target={target:?} actual={actual:?} error=[0,0]"
                );
            }
        }
        assert!(!session.world().game_mode.menu.active);
        assert_eq!(
            session.persistent_state().unwrap().people.get(1).unwrap(),
            &expected
        );
        let pos = session
            .world()
            .actors
            .get(session.world().actors.find(1, 0).unwrap())
            .unwrap()
            .local_position();
        let wanted = saved.state.config.hero_position().map(f32::from_bits);
        assert_eq!([pos.x, pos.y, pos.z], [wanted[0], wanted[1], wanted[2]]);
        let at = session.tick();
        let digest = session.last_digest().to_owned();
        let state = session.persistent_state().unwrap().clone();
        for _ in 0..20 {
            session.run()?;
        }
        session.seek(at, |_| false)?;
        assert_eq!(session.last_digest(), digest);
        assert_eq!(session.persistent_state().unwrap(), &state);
        assert_eq!(effects(&session), expected_effects);
        println!(
            "SAVE_CYCLE cycle={cycle} speed={speed} position={pos:?} bonuses_rebuilt_once=true checkpoint_exact=true"
        );
        std::fs::remove_file(store.slot_path(cycle)?)?;
    }
    std::fs::remove_dir(directory)?;
    Ok(())
}

fn reference_equipment_playback(effectful: bool) -> io::Result<()> {
    use lycoris_engine::{
        pad::{CIRCLE, CROSS, DOWN, Ps2PadState, RIGHT, TRIANGLE, UP},
        personal::PersonalData,
    };
    use lycoris_formats::item_parameters::ItemParameters;
    let mut request = source_request()?;
    request.field_entry = Some(SeedSource::FreshR1);
    request.accuracy_preview = true;
    let (assets, _, _) = SourceAssets::open(&request.game_path)?;
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    let fixture = std::env::var_os("LYCORIS_APP_REFERENCES")
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("LYCORIS_APP_REFERENCES is required for equipment fixtures")
        })?
        .join("equipment/personal.bin");
    let reference_person = PersonalData::from_bytes(&std::fs::read(fixture)?)?;
    let person = seed.ready_mut().unwrap().state.people.get_mut(1).unwrap();
    person.inventory = reference_person.inventory.clone();
    person.set_armor_model(reference_person.armor_model());
    // Verification seed carries the saved inventory/model only. Its live bonus
    // fields belong to the old effect manager and must not be installed twice.
    let parameters = seed.ready().unwrap().resources.item_parameters.clone();
    let table = ItemParameters::parse(&parameters, 1024)?;
    let initial_inventory = seed
        .ready()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory
        .clone();
    let old_weapon = initial_inventory
        .entries()
        .find(|i| i.equipped() && table.record(u32::from(i.item())).unwrap().kind() == 1)
        .unwrap()
        .item();
    let old_armor = initial_inventory
        .entries()
        .find(|i| i.equipped() && table.record(u32::from(i.item())).unwrap().kind() == 2)
        .unwrap()
        .item();
    println!(
        "REFERENCE_INVENTORY count={} old_weapon={old_weapon} old_armor={old_armor}",
        initial_inventory.entries().count()
    );
    request.session_seed = Some(seed);
    let (mut session, _) = start_session(&request, || false)?;
    let source = lycoris_formats::source::open_source(
        &request.game_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )
    .map_err(|e| io::Error::other(e.to_string()))?;
    let page = crate::camp_personal_draw::CampPersonalPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut pad = Ps2PadState::default();
    let mut phase = 0;
    let mut next = 430;
    let mut weapon = 0;
    let mut armor = 0;
    let mut target = 0;
    let mut saved_position = None;
    // Two distinct copies of586, then replace only the first with587 and584.
    // These are actual compact rows from the supplied reference inventory.
    let swaps = [(2u8, 586u16), (3, 586), (2, 587), (2, 584)];
    let mut swap = 0usize;
    let mut duplicate_index = None;
    let mut duplicate_checkpoint = None;
    let bonus = |p: &PersonalData| {
        [0x16, 0x1a, 0x1e, 0x22]
            .map(|o| i16::from_le_bytes(p.prefix()[o..o + 2].try_into().unwrap()))
    };
    if effectful {
        assert_eq!(
            bonus(session.persistent_state().unwrap().people.get(1).unwrap()),
            [0, 10, 0, 3]
        );
        println!("EFFECT_INITIAL bonuses=[0,10,0,3] (equipped DEF+10 and skill Luck+3)");
    }
    let mut before_armor_children = Vec::new();
    let mut before_armor_resources = Vec::new();
    let mut duplicate_equipment_checkpoint = None;
    let mut held_buttons = 0;
    let mut button_release_tick = 0;
    let mut verified_armor_detach = false;
    for tick in 0..3600 {
        let mut held = match tick {
            180 => TRIANGLE,
            280 | 340 | 410 => CROSS,
            380 => RIGHT,
            _ => 0,
        };
        if tick >= next {
            let world = session.world();
            let list = world
                .game_mode
                .menu
                .status_personal
                .and_then(|p| p.equipment);
            match phase {
                0 => {
                    let list = list.expect("weapon list did not open");
                    target = list.rows[..usize::from(list.count)]
                        .iter()
                        .position(|row| {
                            !row.equipped
                                && if effectful {
                                    row.item == 127
                                } else {
                                    table.record(u32::from(row.item)).unwrap().special_effect() == 0
                                }
                        })
                        .unwrap() as u8;
                    weapon = list.rows[usize::from(target)].item;
                    println!(
                        "REFERENCE_WEAPON rows={} target={target} item={weapon}",
                        list.count
                    );
                    saved_position = Some(
                        world
                            .actors
                            .get(world.actors.find(1, 0).unwrap())
                            .unwrap()
                            .local_position(),
                    );
                    phase = 1;
                }
                1 => {
                    if list.unwrap().selected == target {
                        held = CROSS;
                        phase = 2;
                    } else {
                        held = DOWN;
                    }
                }
                2 if list.is_none() => {
                    held = DOWN;
                    phase = 3;
                }
                3 => {
                    held = CROSS;
                    phase = 4;
                }
                4 => {
                    let list = list.expect("armor list did not open");
                    target = list.rows[..usize::from(list.count)]
                        .iter()
                        .position(|row| {
                            !row.equipped
                                && (if effectful {
                                    row.item == 329
                                } else {
                                    table.record(u32::from(row.item)).unwrap().special_effect() == 0
                                })
                                && table.record(u32::from(row.item)).unwrap().modeling_value()
                                    != table.record(u32::from(old_armor)).unwrap().modeling_value()
                        })
                        .unwrap() as u8;
                    armor = list.rows[usize::from(target)].item;
                    println!(
                        "REFERENCE_ARMOR rows={} target={target} item={armor}",
                        list.count
                    );
                    phase = 5;
                }
                5 => {
                    let list = list.unwrap();
                    if list.selected + 1 == list.count {
                        assert!((f32::from_bits(list.hand.y_bits) - 225.0).abs() < 0.001);
                        let mut quads = Vec::new();
                        let mut images = Vec::new();
                        let mut notes = Vec::new();
                        crate::camp_personal_draw::draw(
                            &mut quads,
                            &mut images,
                            &page,
                            &world.game_mode.menu,
                            world.game_mode.menu.personal_facts.as_ref().unwrap(),
                            lycoris_render::view::DisplayMode::SixteenNine,
                            &font,
                            None,
                            &mut notes,
                        )?;
                        let hand = quads.iter().find(|q| q.priority == 913).unwrap();
                        assert_eq!(hand.rect[1], 47.0);
                        println!(
                            "REFERENCE_ARMOR_END selected={} top={} hand={:?}",
                            list.selected, list.top, hand.rect
                        );
                        held = DOWN;
                        phase = 6;
                    } else {
                        held = DOWN;
                    }
                }
                6 => {
                    if list.unwrap().selected == target {
                        let parent = world.actors.find(1, 0).unwrap();
                        let elements = world
                            .equipment_lists
                            .get(usize::from(parent.index))
                            .unwrap()
                            .elements();
                        let inventory = &session
                            .persistent_state()
                            .unwrap()
                            .people
                            .get(1)
                            .unwrap()
                            .inventory;
                        assert!(
                            elements.iter().all(|e| inventory
                                .entries()
                                .any(|i| i.item() == e.item && i.equipped())),
                            "fixture elements must all be covered by native equipped-item detach"
                        );
                        before_armor_children = elements
                            .iter()
                            .flat_map(|e| e.models.iter().filter_map(|s| s.character))
                            .collect();
                        assert!(
                            !before_armor_children.is_empty(),
                            "weapon display must create a native list child before armor detach"
                        );
                        let mut release_counts = std::collections::BTreeMap::<u16, u32>::new();
                        for model in elements
                            .iter()
                            .flat_map(|e| &e.models)
                            .filter(|s| s.number != 0)
                        {
                            *release_counts.entry(model.number).or_default() +=
                                1 + u32::from(model.character.is_some());
                        }
                        before_armor_resources = release_counts
                            .into_iter()
                            .map(|(character, releases)| {
                                let model = world
                                    .model_resources
                                    .model(lycoris_engine::model_resources::Key {
                                        character,
                                        selector: 1,
                                    })
                                    .unwrap()
                                    .references;
                                let animation = world
                                    .model_resources
                                    .animation(lycoris_engine::model_resources::Key {
                                        character,
                                        selector: 0x1801,
                                    })
                                    .unwrap()
                                    .references;
                                assert!(model >= releases && animation >= releases);
                                (character, model, animation, releases)
                            })
                            .collect();
                        held = CROSS;
                        phase = 7;
                    } else {
                        held = DOWN;
                    }
                }
                7 if list.is_none() => {
                    for id in &before_armor_children {
                        assert!(
                            world.actors.get(*id).is_none(),
                            "USA armor detach must release old equipped children"
                        );
                    }
                    assert!(
                        world
                            .equipment_lists
                            .get(usize::from(world.actors.find(1, 0).unwrap().index))
                            .unwrap()
                            .elements()
                            .is_empty(),
                        "native detach destroys equipped elements, not only their child pointers"
                    );
                    for &(character, model_before, animation_before, releases) in
                        &before_armor_resources
                    {
                        let model = world
                            .model_resources
                            .model(lycoris_engine::model_resources::Key {
                                character,
                                selector: 1,
                            })
                            .map_or(0, |n| n.references);
                        let animation = world
                            .model_resources
                            .animation(lycoris_engine::model_resources::Key {
                                character,
                                selector: 0x1801,
                            })
                            .map_or(0, |n| n.references);
                        assert_eq!(
                            model,
                            model_before - releases,
                            "equipment model {character} releases"
                        );
                        assert_eq!(
                            animation,
                            animation_before - releases,
                            "equipment animation {character} releases"
                        );
                    }
                    verified_armor_detach = true;
                    println!(
                        "REFERENCE_ARMOR_DETACH released_children={}",
                        before_armor_children.len()
                    );

                    held = DOWN;
                    phase = 16;
                }
                16 => {
                    held = CROSS;
                    phase = 17;
                }
                17 => {
                    let list = list.expect("accessory list did not open");
                    assert!(
                        list.count > 8,
                        "reference must exercise a long accessory list"
                    );
                    if list.selected + 1 == list.count {
                        assert!(list.top > 0);
                        assert!((f32::from_bits(list.hand.y_bits) - 225.0).abs() < 0.001);
                        let mut quads = Vec::new();
                        let mut images = Vec::new();
                        let mut notes = Vec::new();
                        crate::camp_personal_draw::draw(
                            &mut quads,
                            &mut images,
                            &page,
                            &world.game_mode.menu,
                            world.game_mode.menu.personal_facts.as_ref().unwrap(),
                            lycoris_render::view::DisplayMode::SixteenNine,
                            &font,
                            None,
                            &mut notes,
                        )?;
                        let hand = quads.iter().find(|q| q.priority == 913).unwrap();
                        assert_eq!(hand.rect[1], 47.0);
                        println!(
                            "REFERENCE_LONG_LIST_END count={} selected={} top={} hand={:?}",
                            list.count, list.selected, list.top, hand.rect
                        );
                        if effectful {
                            phase = 20;
                        } else {
                            held = CIRCLE;
                            phase = 18;
                        }
                    } else {
                        held = DOWN;
                    }
                }
                20 => {
                    let list = list.expect("accessory effect list did not open");
                    target = list.rows[..usize::from(list.count)]
                        .iter()
                        .position(|r| r.item == swaps[swap].1 && !r.equipped)
                        .expect("reference effect item absent") as u8;
                    let row = list.rows[usize::from(target)];
                    let expected = match swap {
                        0 => [0, 0, 0, 0, 5],
                        1 => [0, 0, -10, 0, 5],
                        2 => [0, 0, 0, 0, 10],
                        3 => [0, 0, 0, 2, -15],
                        _ => unreachable!(),
                    };
                    assert_eq!(row.delta, Some(expected), "accessory preview swap={swap}");
                    // Merely opening/previewing must not mutate HP, active
                    // bonuses, or the count of duplicate effect records.
                    let p = session.persistent_state().unwrap().people.get(1).unwrap();
                    let expected_before =
                        [[0, 10, 0, 3], [0, 10, 0, 8], [0, 0, 0, 13], [0, 0, 0, 23]][swap];
                    assert_eq!(bonus(p), expected_before);
                    if swap == 1 {
                        duplicate_index = Some(row.index);
                    }
                    println!(
                        "EFFECT_PREVIEW swap={swap} item={} index={} delta={expected:?} bonuses={:?}",
                        row.item,
                        row.index,
                        bonus(p)
                    );
                    phase = 21;
                }
                21 => {
                    if list.unwrap().selected == target {
                        held = CROSS;
                        phase = 22;
                    } else {
                        held = DOWN;
                    }
                }
                22 if list.is_none() => {
                    let p = session.persistent_state().unwrap().people.get(1).unwrap();
                    assert_eq!(
                        bonus(p),
                        [[0, 10, 0, 8], [0, 0, 0, 13], [0, 0, 0, 23], [0, 0, 2, 8]][swap]
                    );
                    let effects = world
                        .special_effects
                        .as_ref()
                        .unwrap()
                        .for_character(1, 0)
                        .unwrap();
                    let luck = effects
                        .elements
                        .iter()
                        .filter(|e| e.id == 0x2071)
                        .map(|e| e.value)
                        .collect::<Vec<_>>();
                    assert_eq!(luck, [vec![5], vec![5, 5], vec![5, 15], vec![5]][swap]);
                    if swap >= 1 {
                        assert!(
                            p.inventory
                                .get(u32::from(duplicate_index.unwrap()))
                                .unwrap()
                                .equipped()
                        );
                    }
                    assert!(effects.contains(0x5006, 0xffff));
                    assert!(effects.contains(0x2037, 0xffff));
                    let shown = world.game_mode.menu.personal_facts.as_ref().unwrap().stats;
                    assert_eq!(shown.evasion, 13 + bonus(p)[2] as u32);
                    assert_eq!(shown.luck, 27 + bonus(p)[3] as u32);
                    println!(
                        "EFFECT_COMMIT swap={swap} bonuses={:?} luck_records={luck:?}",
                        bonus(p)
                    );
                    if swap == 1 {
                        duplicate_equipment_checkpoint = Some(world.equipment_lists.clone());
                        duplicate_checkpoint = Some((
                            session.tick(),
                            session.last_digest().to_owned(),
                            world.special_effects.clone(),
                            p.to_bytes(),
                        ));
                    }
                    swap += 1;
                    if swap == swaps.len() {
                        held = TRIANGLE;
                        phase = 8;
                        next = tick + 120;
                    } else {
                        phase = 23;
                    }
                }
                23 => {
                    let current = world.game_mode.menu.status_personal.unwrap().focus - 3;
                    if current == swaps[swap].0 {
                        held = CROSS;
                        phase = 20;
                    } else {
                        held = if current < swaps[swap].0 { DOWN } else { UP };
                    }
                }
                18 if list.is_none() => {
                    held = TRIANGLE;
                    phase = 8;
                    next = tick + 120;
                }
                8 => {
                    assert!(!world.game_mode.menu.active);
                    assert!(!world.game_mode.equipment_return_pending);
                    let live = world.actors.get(world.actors.find(1, 0).unwrap()).unwrap();
                    assert!(live.data_attached);
                    assert_eq!(
                        live.modelling_selector,
                        Some(table.record(u32::from(armor))?.modeling_value() as u8)
                    );
                    assert_eq!(Some(live.local_position()), saved_position);
                    assert!(verified_armor_detach);
                    // No direct EquipAll exists in USA camp Exit2 or Attach callback.
                    // Any later child must be created by an actual display request;
                    // absence here is not replaced with synthetic link retention.
                    println!(
                        "REFERENCE_RETURN_EQUIPMENT elements={}",
                        world
                            .equipment_lists
                            .get(usize::from(live.id.index))
                            .unwrap()
                            .elements()
                            .len()
                    );
                    let inventory = &session
                        .persistent_state()
                        .unwrap()
                        .people
                        .get(1)
                        .unwrap()
                        .inventory;
                    for item in [weapon, armor] {
                        assert!(
                            inventory
                                .entries()
                                .find(|i| i.item() == item)
                                .unwrap()
                                .equipped()
                        );
                    }
                    for item in [old_weapon, old_armor] {
                        assert!(
                            !inventory
                                .entries()
                                .find(|i| i.item() == item)
                                .unwrap()
                                .equipped()
                        );
                    }
                    println!(
                        "REFERENCE_RETURN tick={tick} weapon={weapon} armor={armor} model={:?} position={:?}",
                        live.modelling_selector,
                        live.local_position()
                    );
                    if effectful {
                        assert_eq!(
                            bonus(session.persistent_state().unwrap().people.get(1).unwrap()),
                            [0, 0, 2, 8]
                        );
                    }
                    held = TRIANGLE;
                    phase = 9;
                    next = tick + 100;
                }
                9 => {
                    held = CROSS;
                    phase = 10;
                    next = tick + 60;
                }
                10 => {
                    held = CROSS;
                    phase = 11;
                    next = tick + 40;
                }
                11 => {
                    held = RIGHT;
                    phase = 12;
                    next = tick + 30;
                }
                12 => {
                    held = CROSS;
                    phase = 13;
                    next = tick + 30;
                }
                13 => {
                    let list = list.unwrap();
                    assert!(
                        list.rows[..usize::from(list.count)]
                            .iter()
                            .any(|r| r.item == weapon && r.equipped)
                    );
                    println!(
                        "REFERENCE_REOPEN rows={:?}",
                        &list.rows[..usize::from(list.count)]
                    );
                    held = CIRCLE;
                    phase = 14;
                }
                14 => {
                    held = TRIANGLE;
                    phase = 15;
                    next = tick + 120;
                }
                15 => {
                    assert!(!world.game_mode.menu.active);
                    if effectful {
                        let (at, digest, effects, personal) = duplicate_checkpoint.take().expect(
                            "effect playback must capture the duplicate-accessory checkpoint",
                        );
                        session.seek(at, |_| false)?;
                        assert_eq!(session.last_digest(), digest);
                        assert_eq!(session.world().special_effects, effects);
                        assert_eq!(
                            Some(&session.world().equipment_lists),
                            duplicate_equipment_checkpoint.as_ref()
                        );
                        assert_eq!(
                            session
                                .persistent_state()
                                .unwrap()
                                .people
                                .get(1)
                                .unwrap()
                                .to_bytes(),
                            personal
                        );
                        println!(
                            "EFFECT_RESTORE tick={} digest={digest} exact_personal_and_duplicate_records=true",
                            at.0
                        );
                    }
                    return Ok(());
                }
                _ => {}
            }
            if next <= tick {
                next = tick + 20;
            }
        }
        let sticks = if (140..150).contains(&tick) {
            [255, 128, 128, 128]
        } else {
            [128; 4]
        };
        if held != 0 {
            held_buttons = held;
            button_release_tick = tick + 8;
        } else if tick < button_release_tick {
            held = held_buttons;
        }
        pad.sample(true, held, sticks, [0; 12]);
        session.set_pad_state(pad);
        session.run().map_err(|e| {
            io::Error::other(format!("reference playback tick={tick} phase={phase}: {e}"))
        })?;
    }
    Err(io::Error::other(format!(
        "reference playback timeout phase={phase}"
    )))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and bounded field playback"]
fn new_game_runs_retail_startup_to_first_field_map() -> io::Result<()> {
    let request = source_request()?;
    let (mut session, facts) = start_session(&request, || false)?;
    assert_eq!(facts.build, GameBuild::Usa);
    assert_eq!(session.prepared().entry.file, 500);
    assert_eq!(session.prepared().entry.script, 1);
    assert_eq!(session.world().playtime.map(|time| time.seconds()), Some(0));
    assert_eq!(
        session.session_seed().map(|seed| seed.provenance.source),
        Some(SeedSource::NewGame)
    );
    let mut movie: Option<(u64, u64, usize)> = None;
    let mut movie_finished = false;
    for step in 0..600 {
        if session.world().field_active && session.world().map.displayed.is_some() {
            assert!(
                movie_finished,
                "first field arrived before retail movie 7 completed"
            );
            println!(
                "NEW_GAME_FIELD tick={} map={:?} startup={:?} playtime={:?} movie7=NaturalEnd",
                session.tick().0,
                session.world().map.displayed,
                session
                    .persistent_state()
                    .and_then(|state| state.config.startup_script()),
                session.world().playtime.map(|time| time.seconds()),
            );
            return Ok(());
        }
        if let Some((generation, serial, acquired_at)) = movie {
            if !movie_finished && step == acquired_at + 4 {
                assert_eq!(
                    session.interpreter().slot(0).and_then(|slot| slot.cursor.0),
                    Some(1592),
                    "retail movie 7 must hold the native script-1 wait"
                );
                session.submit_movie_feedback(MovieFeedback {
                    generation,
                    serial,
                    kind: MovieFeedbackKind::NaturalEnd,
                })?;
                movie_finished = true;
            }
        }
        let outcome = session.run().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "New Game startup stopped at tick {}: {error}",
                    session.tick().0
                ),
            )
        })?;
        for request in &outcome.movie.requests {
            if let MovieRequestKind::Play(play) = request.kind {
                if play.id == 7 {
                    assert!(movie.is_none(), "movie 7 requested more than once");
                    movie = Some((request.generation, request.serial, step));
                    assert_eq!(play.toc_file, 14);
                }
            }
        }
    }
    let live = session
        .interpreter()
        .slots()
        .iter()
        .filter(|slot| slot.live())
        .map(|slot| {
            (
                slot.index,
                slot.script_number,
                slot.cursor.0,
                slot.values.mode,
            )
        })
        .collect::<Vec<_>>();
    Err(io::Error::other(format!(
        "New Game startup did not reach a displayed field map by tick {}: state={:?} map={:?} live_slots={live:?}",
        session.tick().0,
        session.state(),
        session.world().map.displayed
    )))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; writes only a unique temporary host-save slot"]
fn real_source_save_slot_reopens_as_explicit_continue() -> io::Result<()> {
    let request = source_request()?;
    let (assets, build, _) = SourceAssets::open(&request.game_path)?;
    assert_eq!(build, GameBuild::Usa);
    let initializer = assets.session_initializer_assets()?;
    let (seed, report) = initializer.new_game_executed()?;
    assert!(report.finished);
    let state = seed
        .ready()
        .ok_or_else(|| io::Error::other("new-game seed absent"))?
        .state
        .clone();
    assert_eq!(state.config.startup_script(), Some((500, 1)));

    let directory = std::env::temp_dir().join(format!(
        "lycoris-p162526-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos()
    ));
    let store = SaveStore::new(&directory);
    let slot = 42;
    let outcome = store.save(slot, build, &state, 17, SaveDecision::SaveIfEmpty)?;
    assert_eq!(outcome, SaveOutcome::Saved);
    let saved = store.load(slot)?; // Explicit host selection; no newest-slot inference.
    assert_eq!(saved.playtime, 17);
    assert_eq!(saved.state.config.startup_script(), Some((500, 1)));
    let restored = initializer.from_normal_save(&saved)?;
    let ready = restored
        .ready()
        .ok_or_else(|| io::Error::other("explicit Continue seed absent"))?;
    assert_eq!(ready.provenance.source, SeedSource::NormalSave);
    let (active_map, _) = saved.state.config.field_map_and_stand();
    assert_eq!(
        ready.entry.active_map,
        (active_map != 0).then_some(u32::from(active_map))
    );
    let return_location = saved.state.config.return_location();
    assert_eq!(
        ready.entry.return_location,
        (return_location.map != 0).then_some(return_location)
    );
    let mut continue_request = request;
    continue_request.field_entry = Some(SeedSource::NormalSave);
    continue_request.session_seed = Some(restored);
    continue_request.normal_playtime = Some(saved.playtime);
    let (session, facts) = start_session(&continue_request, || false)?;
    assert_eq!(facts.build, GameBuild::Usa);
    assert_eq!(session.prepared().entry.file, 500);
    assert_eq!(session.prepared().entry.script, 1);
    assert_eq!(
        session.world().playtime.map(|time| time.seconds()),
        Some(17)
    );
    assert_eq!(
        session
            .persistent_state()
            .and_then(|value| value.config.startup_script()),
        None, // Field Step1 consumed the saved startup pair at entry.
    );
    println!(
        "EXPLICIT_CONTINUE slot={slot} file=500 script=1 playtime=17 source={:?}",
        session.session_seed().map(|seed| seed.provenance.source)
    );
    std::fs::remove_file(store.slot_path(slot)?)?;
    std::fs::remove_dir(&directory)?;
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and strict ordinary camp lifecycle"]
fn initialized_field_triangle_enters_and_exits_camp() -> io::Result<()> {
    use lycoris_engine::pad::{CIRCLE, Ps2PadState, TRIANGLE};
    let mut request = source_request()?;
    // R2 is the distinct source-qualified debug initializer, never a New Game
    // shortcut. It produces a real field map and task owner for camp admission.
    request.field_entry = Some(SeedSource::DebugR2);
    let (mut session, facts) = start_session(&request, || false)?;
    assert_eq!(facts.build, GameBuild::Usa);
    assert!(session.is_field());
    let map = session.world().map.displayed;
    let mut pad = Ps2PadState::default();
    let mut entered = false;
    let mut entered_at: Option<usize> = None;
    let mut exited = false;
    let mut stages = Vec::new();
    for tick in 0..900 {
        let held = if tick == 180 {
            TRIANGLE
        } else if entered_at.is_some_and(|at| tick == at + 30) {
            CIRCLE
        } else {
            0
        };
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        if let Err(error) = session.run() {
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "strict camp attempt stopped at tick {} map={:?} stages={stages:?}: {error}",
                    session.tick().0,
                    session.world().map.displayed
                ),
            ));
        }
        let mode = &session.world().game_mode;
        if stages.last().copied() != Some((mode.pending, mode.stage)) {
            stages.push((mode.pending, mode.stage));
        }
        if mode.menu.active || mode.stage == 3 {
            entered = true;
            entered_at.get_or_insert(tick);
        }
        if entered && mode.pending == 0 && mode.stage == 0 && !mode.menu.active {
            exited = true;
            break;
        }
    }
    println!(
        "CAMP_SOURCE map={map:?} tick={} stages={stages:?} entered={entered} exited={exited}",
        session.tick().0
    );
    assert!(
        entered,
        "Triangle did not enter ordinary camp from source field"
    );
    assert!(exited, "Circle did not restore source field after camp");
    assert_eq!(session.world().map.displayed, map);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and a settled source field task"]
fn settled_source_field_save_reopens_selected_slot() -> io::Result<()> {
    use lycoris_engine::pad::Ps2PadState;
    let mut request = source_request()?;
    request.field_entry = Some(SeedSource::DebugR2);
    request.normal_playtime = Some(17);
    let (mut session, facts) = start_session(&request, || false)?;
    assert_eq!(facts.build, GameBuild::Usa);
    let mut pad = Ps2PadState::default();
    let mut captured = None;
    for _ in 0..600 {
        pad.sample(true, 0, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        if let Err(error) = session.run() {
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "source field save admission stopped at tick {}: {error}",
                    session.tick().0
                ),
            ));
        }
        match session.world().capture_normal_save() {
            Ok(save) => {
                captured = Some(save);
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "source field save refused at tick {}: {error}",
                        session.tick().0
                    ),
                ));
            }
        }
    }
    let save = captured.ok_or_else(|| {
        io::Error::other(format!(
            "source field did not admit a normal save by tick {}",
            session.tick().0
        ))
    })?;
    let original_map = u32::from(save.state.config.field_map_and_stand().0);
    assert_ne!(original_map, 0);
    let directory = std::env::temp_dir().join(format!(
        "lycoris-p162526-live-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos()
    ));
    let store = SaveStore::new(&directory);
    let slot = 43;
    assert_eq!(
        store.save(
            slot,
            save.build,
            &save.state,
            save.playtime,
            SaveDecision::SaveIfEmpty
        )?,
        SaveOutcome::Saved
    );
    let loaded = store.load(slot)?;
    assert_eq!(
        loaded.state.config.field_map_and_stand().0,
        original_map as u16
    );
    assert_eq!(loaded.playtime, save.playtime);
    let (assets, build, _) = SourceAssets::open(&request.game_path)?;
    assert_eq!(build, GameBuild::Usa);
    let seed = assets
        .session_initializer_assets()?
        .from_normal_save(&loaded)?;
    assert_eq!(
        seed.ready().and_then(|ready| ready.entry.active_map),
        Some(original_map)
    );
    let mut continue_request = request;
    continue_request.field_entry = Some(SeedSource::NormalSave);
    continue_request.session_seed = Some(seed);
    continue_request.normal_playtime = Some(loaded.playtime);
    let (continued, _) = start_session(&continue_request, || false)?;
    assert_eq!(continued.world().map.displayed, Some(original_map));
    assert_eq!(
        continued.world().playtime.map(|time| time.seconds()),
        Some(loaded.playtime)
    );
    println!(
        "LIVE_SAVE_CONTINUE slot={slot} map={original_map} playtime={} source_tick={}",
        loaded.playtime,
        session.tick().0
    );
    std::fs::remove_file(store.slot_path(slot)?)?;
    std::fs::remove_dir(&directory)?;
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and a real New Game profile"]
fn camp_items_child_projects_live_source_inventory_and_returns() -> io::Result<()> {
    use lycoris_engine::message::window_items::{CampItemsChild, ItemTab, ItemsPhase};
    use lycoris_formats::item_parameters::ItemParameters;
    let request = source_request()?;
    let (session, facts) = start_session(&request, || false)?;
    assert_eq!(facts.build, GameBuild::Usa);
    let seed = session
        .session_seed()
        .ok_or_else(|| io::Error::other("New Game seed missing"))?;
    let table = ItemParameters::parse(
        &seed.resources.item_parameters,
        seed.resources.item_parameters.len() / 28,
    )?;
    let mut inventory = seed
        .state
        .people
        .get(1)
        .ok_or_else(|| io::Error::other("New Game character 1 missing"))?
        .inventory
        .clone();
    let mut child = CampItemsChild::start(&inventory, &table)?;
    let before = child.visible_rows(&inventory, &table)?;
    let item = (1..seed.resources.item_parameters.len() / 28)
        .find(|&id| {
            table.record(id as u32).is_ok_and(|record| {
                record.kind() != 0
                    && record.bytes()[0x15] & 1 == 0
                    && record.bytes()[0x16] & 0x10 == 0
                    && !before.iter().any(|row| usize::from(row.item) == id)
            })
        })
        .ok_or_else(|| io::Error::other("source has no unused ordinary inventory item"))?;
    assert_eq!(inventory.set_possession_item(&table, item as u32, 1)?, 0);
    let after = child.visible_rows(&inventory, &table)?;
    assert!(after.len() > before.len());
    assert!(
        after
            .iter()
            .any(|row| usize::from(row.item) == item && row.quantity == 1)
    );
    // An external inventory owner removes the row; the native list helper
    // resets a now-out-of-range selected index to zero.
    child.selected_row = after.len() - 1;
    assert_eq!(inventory.set_possession_item(&table, item as u32, -1)?, 0);
    let shrunk = child.visible_rows(&inventory, &table)?;
    assert_eq!(shrunk.len() + 1, after.len());
    assert!(child.refresh_selection(shrunk.len()));
    assert_eq!(child.selected_row, 0);
    assert_eq!(inventory.set_possession_item(&table, item as u32, 1)?, 0);
    let selected_kind = table.record(item as u32)?.kind();
    let selected_tab = match selected_kind {
        1..=3 => ItemTab::Consumables,
        4..=6 | 8 | 9 => ItemTab::Equipment,
        7 => ItemTab::Other,
        _ => ItemTab::All,
    };
    assert!(child.select_tab(selected_tab));
    let cons = child.visible_rows(&inventory, &table)?;
    assert!(cons.iter().any(|row| usize::from(row.item) == item));
    let snapshot = child.clone();
    assert_eq!(snapshot, child);
    let mut digest_before = Vec::new();
    child.fold_digest(&mut |word| digest_before.push(word));
    assert!(child.begin_return());
    assert_eq!(child.phase, ItemsPhase::Returning);
    assert!(!child.move_row(true, cons.len()));
    let mut digest_after = Vec::new();
    child.fold_digest(&mut |word| digest_after.push(word));
    assert_ne!(digest_before, digest_after);
    assert_eq!(child.retained_bytes(), 0);
    println!(
        "CAMP_ITEMS_SOURCE before={} after={} consumables={} added_item={item}",
        before.len(),
        after.len(),
        cons.len()
    );
    Ok(())
}
