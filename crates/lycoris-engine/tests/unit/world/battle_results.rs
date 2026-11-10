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
    world.application.stick_as_dpad = 1;
    world.battle_results_window_message(3)?;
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
    assert_eq!(world.application.stick_as_dpad, 1);
    assert_eq!(world.application.flags_176 & 0x20, 0);
    world.battle_results_window_message(2)?;
    assert!(world.battle.presentation.results.is_none());
    assert!(world.messages.open_windows.is_empty());
    assert_eq!(world.application.stick_as_dpad, 7);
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
    assert_eq!(world.application.stick_as_dpad, 7);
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

/// Weapon 1 has names; weapon 2's slot is empty (a technique file whose
/// record walk finds nothing, SetupTecData USA31BDC8..31BEAC).
struct TechniqueSlots;
impl EventAssets for TechniqueSlots {
    fn prepared_camp_technique_names(
        &mut self,
        _character: u16,
        _style: u8,
        weapon_class: u8,
    ) -> io::Result<Option<Arc<[u8]>>> {
        if weapon_class == 1 {
            return Ok(Some(Arc::from(&b"RMF1"[..])));
        }
        let mut empty_file = vec![0u8; 16];
        empty_file[..4].copy_from_slice(b"0FDC");
        lycoris_formats::camp_technique::TechniqueData::parse(&empty_file, 1, 0, weapon_class)
            .map(|data| Some(Arc::from(data.rmf)))
    }
}

#[test]
fn results_leave_an_empty_technique_slot_without_a_name() -> io::Result<()> {
    // GetTecMsg USA3F0440 attaches no message for the empty slot and the
    // results page carries on.
    let mut text = BTreeMap::new();
    results_technique_text(&mut TechniqueSlots, 1, 0, &[1, 2], &mut text)?;
    assert!(text.contains_key(&(TECHNIQUE_TEXT_BASE + 1)));
    assert!(!text.contains_key(&(TECHNIQUE_TEXT_BASE + 2)));
    // An archive that is not admitted yet stays a host error.
    assert!(results_technique_text(&mut NoSources, 1, 0, &[1], &mut BTreeMap::new()).is_err());
    Ok(())
}
