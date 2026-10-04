use super::*;
use crate::{
    checkpoint::WorldState,
    combat::{results_presentation::ResultsState, runtime::BattleRuntime, setup::BattleSetup},
    flags::EventFlags,
    interpreter::Interpreter,
    pad,
    rng::EngineRandom,
    world::application::TaskArtifact,
};
use lycoris_core::GameBuild;
use lycoris_formats::paf::{Paf, Primitive, Sequence, TexturePageImage};

struct NoSources;
impl EventAssets for NoSources {}

fn texture(value: u8) -> io::Result<Arc<TexturePageImage>> {
    let mut bytes = vec![0; 0xf0];
    bytes[..4].copy_from_slice(b"FIS\0");
    bytes[0x10..0x12].copy_from_slice(&0x1004u16.to_le_bytes());
    bytes[0x1c..0x20].copy_from_slice(&0x30u32.to_le_bytes());
    bytes[0x40..0x44].copy_from_slice(&[2, 0, 2, 0]);
    bytes[0x44..0x48].copy_from_slice(&16u32.to_le_bytes());
    bytes[0x48..0x4c].copy_from_slice(&0x50u32.to_le_bytes());
    bytes[0xe0..0xf0].fill(value);
    Ok(Arc::new(TexturePageImage::new(bytes, 0, 16)?))
}

fn world() -> World {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.battle.runtime = Some(BattleRuntime::new(BattleSetup::default(), false));
    world
}

fn preload(world: &mut World) {
    assert!(world.application.set_process_task(5, 2).is_some());
    assert!(world.application.publish_artifact(TaskArtifact {
        number: 5,
        disk: 31,
        overlay_index: 6,
        sha256: "validated-results-test-source".into(),
        decoded: Arc::from([1, 2, 3]),
    }));
    assert!(world.application.publish_preloaded(5));
    world
        .messages
        .windows
        .set_overlay_running(crate::message::window::Overlay::BattleEnd, true);
}

struct Panels;
impl ResultsPresentationHost for Panels {
    fn paf(&mut self, _member: u16) -> io::Result<Arc<Paf>> {
        Ok(Arc::new(
            Sequence {
                clock: 0.0,
                offset: [0; 2],
                primitives: (0..40)
                    .map(|index| Primitive {
                        position: Some([index * 4, 0]),
                        depth: Some(940),
                        size: Some([100, 16]),
                        ..Default::default()
                    })
                    .collect(),
                scratch_records: 0,
            }
            .snapshot(),
        ))
    }
    fn paf_offset(&mut self, _member: u16) -> io::Result<i16> {
        Ok(0)
    }
    fn wide(&self) -> bool {
        false
    }
    fn execute(&mut self, _command: ResultsCommand) -> io::Result<()> {
        Ok(())
    }
    fn swap(&mut self, _index: u32, _incoming: ItemInfo) -> io::Result<Option<ItemInfo>> {
        panic!("lifecycle tests must not exchange inventory")
    }
    fn inventory(&mut self) -> io::Result<Vec<crate::combat::reward_results::ResultInventoryRow>> {
        panic!("lifecycle tests must not inspect inventory")
    }
    fn character_status(
        &mut self,
        _character: u32,
        _actor: Option<ActorId>,
    ) -> io::Result<(bool, i32, u8)> {
        panic!("empty-party lifecycle tests must not inspect status")
    }
}

fn framed(world: &mut World) -> io::Result<()> {
    // Every exit member aliases one bounded PAF in this in-memory archive.
    // The adapter must resolve real admitted members rather than inventing a
    // fallback animation when FrameOut is dispatched without EventAssets.
    let mut archive = b"Kods".to_vec();
    archive.extend_from_slice(&0x110u32.to_le_bytes());
    archive.extend_from_slice(&vec![0; 0x110 * 4]);
    archive.extend_from_slice(b"PAF1");
    archive.extend_from_slice(&[0; 4]);
    archive.extend_from_slice(&2u16.to_le_bytes());
    archive.extend_from_slice(&40u16.to_le_bytes());
    archive.extend_from_slice(&[0; 16]);
    let end = archive.len() as u64;
    world.script_sprites.admit_prepared_paf(
        0x18,
        Arc::new(lycoris_formats::paf::PafArchive {
            id: 4,
            span: 0..end,
            bytes: archive,
        }),
    )?;
    world
        .script_sprites
        .admit_prepared_texture(0x18, 6, 1, texture(1)?)?;
    world.script_sprites.admit_prepared_texture(
        RESULTS_ITEM_TEXTURE_SLOT as usize,
        0,
        0x24,
        texture(2)?,
    )?;
    world.script_sprites.admit_prepared_texture(
        RESULTS_FACE_TEXTURE_SLOT as usize,
        0xff,
        0x19,
        texture(3)?,
    )?;
    world
        .battle
        .sources
        .textures
        .insert(0x18, (6, 1, 0xffff, false));
    world.battle.sources.ready_pafs.insert(0x18);
    world.battle.sources.ready_textures.extend([
        0x18,
        RESULTS_ITEM_TEXTURE_SLOT,
        RESULTS_FACE_TEXTURE_SLOT,
    ]);
    world.battle.sources.loaded_parameter_kinds.insert(5);
    let manager = world.battle.presentation.results.as_mut().unwrap();
    manager.admit(Arc::from(vec![0; 0x200]), BTreeMap::new())?;
    manager.finish_loading(25)?;
    manager.frame_in(
        ResultsWindowFacts {
            experience: 25,
            ..Default::default()
        },
        7,
        1.0,
        &mut Panels,
    )?;
    manager.state = ResultsState::Experience;
    world.application.battle_tactics_pause_byte = 1;
    world.battle_results_window_message(3)?;
    Ok(())
}

#[test]
fn task_five_watcher_requires_admission_and_releases_hold_without_a_task_instance() -> io::Result<()>
{
    let mut world = world();
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(11),
    );
    assert!(world.application.set_process_task(5, 2).is_some());
    world.run_battle_task_watcher(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.application.task_readiness(5), 1);
    world.application.records = Default::default();
    preload(&mut world);
    let slot = world
        .application
        .records
        .iter()
        .position(|row| row.number == 5)
        .unwrap();
    world.run_battle_task_watcher(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.application.records[slot].status, 6);
    assert_eq!(world.application.task_readiness(5), 3);
    assert!(!world.application.records[slot].task_present);
    world.application.records[slot].flags &= !2;
    world.run_battle_task_watcher(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.application.records[slot].status, 7);
    assert_eq!(world.application.task_readiness(5), 4);
    assert!(!world.application.records[slot].task_present);
    assert_eq!(world.application.records[slot].task_ready_byte, 0);
    assert!(
        world.battle.presentation.results.is_none(),
        "starting an overlay does not create window3"
    );
    Ok(())
}

#[test]
fn source_overlay_gate_and_duplicate_start_preserve_clock_capture_and_process_order()
-> io::Result<()> {
    let mut world = world();
    world.application.flags_176 = 0xa0;
    world.messages.obi_window_result = 73;
    world.battle_results_window_message(1)?;
    assert!(world.battle.sources.textures.is_empty());
    assert!(world.battle.presentation.results.is_none());
    assert_eq!(world.application.flags_176, 0xa0);
    assert_eq!(world.messages.obi_window_result, 73);
    preload(&mut world);
    assert_eq!(world.application.task_readiness(5), 3);
    world.battle_results_window_message(1)?;
    assert_eq!(
        world
            .battle
            .sources
            .textures
            .get(&RESULTS_ITEM_TEXTURE_SLOT),
        Some(&(0, 36, 0xffff, true))
    );
    assert!(
        world
            .battle
            .presentation
            .results
            .as_ref()
            .unwrap()
            .resume_time
    );
    assert_eq!(world.application.flags_176, 0x80);
    assert_eq!(world.messages.open_windows, vec![3]);
    assert_eq!(world.input_context(), pad::InputContext::Menus);
    assert!(!world.window_accepting_input());
    world.battle_results_window_message(1)?;
    assert!(
        world
            .battle
            .presentation
            .results
            .as_ref()
            .unwrap()
            .resume_time
    );
    assert_eq!(world.messages.open_windows, vec![3]);
    world.battle_results_window_message(2)?;
    assert_eq!(world.application.flags_176, 0xa0);
    assert!(world.messages.open_windows.is_empty());
    // Readiness4 also admits the source-backed overlay with a null task.
    assert!(world.application.publish_task_state(5, 7, false, 0));
    world.system_parameters = system_parameters::SystemParameterState::from_app_flags_177(2);
    world.battle_results_window_message(1)?;
    assert!(
        !world
            .battle
            .presentation
            .results
            .as_ref()
            .unwrap()
            .resume_time
    );
    world.battle_results_window_message(2)?;
    assert_eq!(world.application.flags_176, 0x80);
    Ok(())
}

#[test]
fn loading_reply_precedes_the_authored_frame_in_request_without_pausing_or_drawing()
-> io::Result<()> {
    let mut world = world();
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "results loading fixture".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    seed.ready_mut()
        .unwrap()
        .state
        .config
        .set_current_character(1);
    world.install_session_seed(seed.ready().unwrap().clone());
    world.battle.tables = Some(Arc::new(crate::combat::assets::BattleSourceTables {
        results_window_native: Arc::from(vec![0; 0x200]),
        results_skill_names: Arc::from([1]),
        battle_window_native: Arc::from(vec![0; 0x10a8]),
        battle_window_text: [(5, Arc::from([1])), (6, Arc::from([2]))].into(),
        ..Default::default()
    }));
    preload(&mut world);
    world.application.battle_tactics_pause_byte = 7;
    world.battle.acquisition.experience = 2400;
    world.battle_results_window_message(1)?;
    assert!(world.battle.sources.face_icons_requested);
    assert_eq!(world.battle_results_window_message(5)?, -2);
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(11),
    );
    world.run_battle_results_window(
        &mut NoSources,
        pad::Ps2PadState::default(),
        1.0,
        &mut interpreter,
    )?;
    assert_eq!(world.battle_results_window_message(5)?, -2);
    world.battle.sources.face_icons_digest = Some([1; 32]);
    world.battle.sources.ready_pafs.insert(0x18);
    world.battle.sources.ready_textures.insert(0x18);
    world
        .battle
        .sources
        .ready_textures
        .insert(RESULTS_ITEM_TEXTURE_SLOT);
    world.run_battle_results_window(
        &mut NoSources,
        pad::Ps2PadState::default(),
        1.0,
        &mut interpreter,
    )?;
    assert_eq!(world.battle_results_window_message(5)?, 0);
    assert_eq!(world.application.battle_tactics_pause_byte, 7);
    assert!(world.battle_results_frames().is_empty());
    assert!(!world.window_accepting_input());
    let manager = world.battle.presentation.results.as_ref().unwrap();
    assert!(!manager.pending_frame);
    assert!(manager.shown, "native constructor display mode2 is visible");
    assert_eq!(manager.total_exp, 2400);
    assert!(world.battle.sources.released_data_files.contains(&0xb8));
    assert!(!world.battle.sources.face_icons_requested);
    // The next authored message, rather than loading completion, requests
    // FrameIn and owns the subsequent pause/child creation.
    world.battle_results_window_message(11)?;
    assert!(
        world
            .battle
            .presentation
            .results
            .as_ref()
            .unwrap()
            .pending_frame
    );
    assert_eq!(world.application.battle_tactics_pause_byte, 7);
    Ok(())
}

#[test]
fn frame_out_restores_pause_before_end_and_duplicate_frame_in_keeps_capture() -> io::Result<()> {
    let mut world = world();
    preload(&mut world);
    world.application.flags_176 = 0x20;
    world.battle_results_window_message(1)?;
    framed(&mut world)?;
    assert!(world.window_accepting_input());
    world.battle_results_window_message(10)?;
    assert!(
        !world
            .battle
            .presentation
            .results
            .as_ref()
            .unwrap()
            .pending_frame
    );
    world.battle_results_window_message(8)?;
    assert!(!world.window_accepting_input());
    world.battle_results_window_message(9)?;
    world.battle_results_window_message(12)?;
    assert!(
        world
            .script_sprites
            .prepared_texture(RESULTS_ITEM_TEXTURE_SLOT)
            .is_none()
    );
    assert!(
        world
            .script_sprites
            .prepared_texture(RESULTS_FACE_TEXTURE_SLOT)
            .is_some()
    );
    assert!(
        world
            .battle
            .presentation
            .results
            .as_ref()
            .unwrap()
            .face_icons_attached()
    );
    assert_eq!(world.application.battle_tactics_pause_byte, 7);
    assert_eq!(world.application.flags_176 & 0x20, 0x20);
    assert!(!world.battle_results_frames().is_empty());
    assert_eq!(world.battle_results_window_message(13)? & 4, 4);
    assert!(!world.window_accepting_input());
    world.battle_results_window_message(2)?;
    assert!(
        world
            .script_sprites
            .prepared_texture(RESULTS_FACE_TEXTURE_SLOT)
            .is_none()
    );
    assert_eq!(world.application.battle_tactics_pause_byte, 7);
    assert!(world.messages.open_windows.is_empty());
    Ok(())
}

#[test]
fn native_result_query_writes_r18_and_absent_poll_is_minus_one() -> io::Result<()> {
    let mut world = world();
    preload(&mut world);
    world.battle_results_window_message(1)?;
    let command = DecodedCommand {
        offset: 0x40,
        header: 0x1b,
        opcode: 0x1b,
        argument: 0,
        operand_count: 1,
        keep_going: false,
        operands: vec![0x0005_0003],
    };
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 1,
        script: 1,
    };
    world.battle.presentation.results.as_mut().unwrap().result = 1;
    world.message_command(&mut NoSources, origin, &command, None, None)?;
    assert_eq!(world.pending_event_values.pop(), Some((18, 1)));
    assert_eq!(world.messages.windows.result, 1);
    world.battle_results_window_message(2)?;
    world.message_command(&mut NoSources, origin, &command, None, None)?;
    assert_eq!(world.pending_event_values.pop(), Some((18, u32::MAX)));
    Ok(())
}

#[test]
fn delivered_pad_checkpoint_replays_results_and_explicit_window_end_restores_pause()
-> io::Result<()> {
    let mut world = world();
    preload(&mut world);
    world.application.flags_176 = 0x20;
    world.battle_results_window_message(1)?;
    framed(&mut world)?;
    world
        .messages
        .windows
        .set_save_load_pad(pad::CROSS, pad::CROSS);
    world.messages.windows.run(1, 1.0, None, None);
    let saved = WorldState::capture(&world);
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(11),
    );
    let mut outcomes = Vec::new();
    for _ in 0..2 {
        saved.restore(&mut world)?;
        world.run_battle_results_window(
            &mut NoSources,
            pad::Ps2PadState::default(),
            1.0,
            &mut interpreter,
        )?;
        assert_eq!(
            world
                .battle
                .presentation
                .results
                .as_ref()
                .unwrap()
                .elapsed_exp,
            25
        );
        assert_eq!(
            world.messages.windows.current_save_load_pad(),
            (pad::CROSS, pad::CROSS)
        );
        outcomes.push(world.seeded_digest("results-delivered-pad".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    assert!(world.application.publish_releasing(5));
    world.run_battle_task_watcher(&mut NoSources, &mut interpreter)?;
    // ReleaseNum retains the held raw8 overlay; GameTaskWatcher does not
    // destroy this row or run Window3's End message (USA2B5228).
    assert_eq!(world.application.task_readiness(5), 6);
    assert!(world.battle.presentation.results.is_some());
    assert_eq!(world.application.battle_tactics_pause_byte, 1);
    assert_eq!(world.application.flags_176 & 0x20, 0);
    world.battle_results_window_message(2)?;
    assert!(world.battle.presentation.results.is_none());
    assert!(world.messages.open_windows.is_empty());
    assert_eq!(world.application.battle_tactics_pause_byte, 7);
    assert_eq!(world.application.flags_176 & 0x20, 0x20);
    assert!(
        world
            .messages
            .windows
            .overlay_running(crate::message::window::Overlay::BattleEnd)
    );
    Ok(())
}

#[test]
fn results_frame_out_releases_item_source_but_keeps_cached_child_pages_until_end_or_body_deletion()
-> io::Result<()> {
    let mut world = world();
    preload(&mut world);
    world.application.flags_176 = 0x20;
    world.battle_results_window_message(1)?;
    framed(&mut world)?;
    let item_image = world
        .script_sprites
        .prepared_texture(RESULTS_ITEM_TEXTURE_SLOT)
        .unwrap();
    let face_image = world
        .script_sprites
        .prepared_texture(RESULTS_FACE_TEXTURE_SLOT)
        .unwrap();
    world.battle_results_window_message(12)?;
    assert!(
        world
            .script_sprites
            .prepared_texture(RESULTS_ITEM_TEXTURE_SLOT)
            .is_none()
    );
    assert!(
        world
            .script_sprites
            .prepared_texture(RESULTS_FACE_TEXTURE_SLOT)
            .is_some()
    );
    assert!(
        !world
            .battle
            .sources
            .textures
            .contains_key(&RESULTS_ITEM_TEXTURE_SLOT)
    );
    assert!(
        !world
            .battle
            .sources
            .ready_textures
            .contains(&RESULTS_ITEM_TEXTURE_SLOT)
    );
    assert!(!world.battle.sources.loaded_parameter_kinds.contains(&5));
    assert!(!world.battle.sources.other_data.contains(&2));
    assert!(!world.battle.sources.other_data.contains(&4));
    assert!(
        world.script_sprites.prepared_texture(0x18).is_some(),
        "Clear owns no common battle texture request"
    );
    assert!(
        world.script_sprites.prepared_paf(0x18).is_some(),
        "Clear owns no common battle PAF request"
    );
    assert!(world.battle.presentation.results.is_some());
    assert_eq!(world.application.battle_tactics_pause_byte, 7);
    assert_eq!(world.application.flags_176 & 0x20, 0x20);
    let frames = world.battle_results_frames();
    let published = world.battle_window_frame().unwrap();
    assert!(Arc::ptr_eq(
        &published
            .texture(RESULTS_ITEM_TEXTURE_SLOT as u16)
            .unwrap()
            .image,
        &item_image
    ));
    assert!(Arc::ptr_eq(
        &published
            .texture(RESULTS_FACE_TEXTURE_SLOT as u16)
            .unwrap()
            .image,
        &face_image
    ));
    assert!(frames.iter().any(|frame| {
        frame.panel == ResultsPanel::Experience
            && frame.draws.iter().any(|draw| {
                matches!(
                    draw.value,
                    ResultDrawValue::Number {
                        value: 25,
                        digits: 7
                    }
                )
            })
    }));
    let saved = WorldState::capture(&world);
    let mut outcomes = Vec::new();
    for _ in 0..2 {
        saved.restore(&mut world)?;
        assert_eq!(
            world.battle_window_frame().unwrap().textures,
            published.textures
        );
        assert_eq!(world.battle_results_frames(), frames);
        for _ in 0..6 {
            world.battle.presentation.run_primitives(1.0)?;
        }
        assert!(!world.battle_results_frames().is_empty());
        world
            .battle
            .presentation
            .results
            .as_mut()
            .unwrap()
            .run(0, 0, 1.0, &mut Panels)?;
        assert!(world.battle_results_exit_textures().is_empty());
        assert!(world.battle_results_frames().is_empty());
        assert!(world.battle.presentation.results.is_some());
        outcomes.push(world.seeded_digest("results-frameout-children".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    saved.restore(&mut world)?;
    // Native TaskEnd may already have removed the shared archive. End must
    // destroy the children without trying to play another unavailable exit.
    world.script_sprites.release_resource(0x61, 0x18)?;
    world.battle_results_window_message(2)?;
    assert!(world.battle.presentation.results.is_none());
    assert!(world.messages.open_windows.is_empty());
    assert!(world.battle_results_frames().is_empty());
    assert!(world.battle_results_exit_textures().is_empty());
    assert!(
        world
            .script_sprites
            .prepared_texture(RESULTS_FACE_TEXTURE_SLOT)
            .is_none()
    );
    world.battle_results_window_message(1)?;
    assert!(world.battle_results_frames().is_empty());
    Ok(())
}

#[test]
fn end_before_face_loading_keeps_an_unowned_atlas_and_native_texture_slots_are_bounded()
-> io::Result<()> {
    let mut world = world();
    preload(&mut world);
    let previous = texture(7)?;
    world.script_sprites.admit_prepared_texture(
        RESULTS_FACE_TEXTURE_SLOT as usize,
        3,
        9,
        previous.clone(),
    )?;
    world
        .script_sprites
        .admit_prepared_texture(41, 2, 4, texture(8)?)?;
    assert!(
        world
            .script_sprites
            .admit_prepared_texture(42, 2, 4, texture(8)?)
            .is_err()
    );
    world
        .script_sprites
        .admit_prepared_texture(9, 2, 4, texture(8)?)?;
    // The native group has42 slots, while EVD's five-bit selector41 aliases9.
    world.script_sprites.command_with_assets(
        &DecodedCommand {
            offset: 0,
            header: 0x60,
            opcode: 0x60,
            argument: 41,
            operand_count: 1,
            keep_going: false,
            operands: vec![0],
        },
        &mut NoSources,
    )?;
    assert!(world.script_sprites.prepared_texture(9).is_none());
    world.battle_results_window_message(1)?;
    world.battle_results_window_message(2)?;
    assert!(Arc::ptr_eq(
        &world
            .script_sprites
            .prepared_texture(RESULTS_FACE_TEXTURE_SLOT)
            .unwrap(),
        &previous
    ));
    assert!(world.script_sprites.prepared_texture(41).is_some());
    assert!(world.battle_results_frames().is_empty());
    Ok(())
}
