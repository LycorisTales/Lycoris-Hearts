use super::*;
use crate::{
    animation_colour::{ColourControllerTrack, ColourModelLayout},
    animation_driver::{ClipAddress, ResolvedClip},
    checkpoint::WorldState,
    complement::{AnimationRequest, ClipFacts},
    flags::EventFlags,
    interpreter::Interpreter,
    model_resources::Key,
    rng::EngineRandom,
};
use std::sync::Arc;

struct CleanupSource {
    old: Arc<[u8]>,
    replacement: Arc<[u8]>,
    script: Arc<[u8]>,
    script_reads: usize,
    fail_model: bool,
    model_calls: usize,
}
impl EventAssets for CleanupSource {
    fn model_selection_exists(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: u8,
    ) -> io::Result<Option<bool>> {
        Ok(Some(true))
    }
    fn model_read_complete(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: u8,
    ) -> io::Result<Option<bool>> {
        Ok(Some(true))
    }
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        _: u16,
        kind: u8,
        _: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        if kind == 0 {
            self.model_calls += 1;
            if self.fail_model {
                return Err(io::Error::other(
                    "injected post-cleanup model admission failure",
                ));
            }
        }
        Ok(Some(crate::character_files::SourceSpan {
            disk: 2038,
            offset: 0,
            length: self.replacement.len() as u64,
        }))
    }
    fn prepare_character_file(
        &mut self,
        _: crate::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(self.replacement.clone()))
    }
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<ColourModelLayout>>> {
        Ok(Some(Arc::new(ColourModelLayout { nodes: vec![] })))
    }
    fn retained_clip_facts(
        &mut self,
        _: ClipAddress,
        source: Arc<[u8]>,
        _: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        assert!(Arc::ptr_eq(&source, &self.old));
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 100.0,
                had_controller: had,
                ..Default::default()
            },
            tracks: 0,
            root_track: None,
            root_rotation_track: None,
            last_key_frame: 100.0,
        }))
    }
    fn retained_animation_binding_tracks(
        &mut self,
        _: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        assert!(Arc::ptr_eq(&source, &self.old));
        Ok(Some(vec![]))
    }
    fn retained_animation_controller_flags(
        &mut self,
        _: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        assert!(Arc::ptr_eq(&source, &self.old));
        Ok(Some([0, 0]))
    }
    fn retained_animation_script(
        &mut self,
        _: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        assert!(Arc::ptr_eq(&source, &self.old));
        self.script_reads += 1;
        Ok(Some(self.script.clone()))
    }
    fn sample_retained_pose(
        &mut self,
        _: PoseRequest<'_>,
        source: Arc<[u8]>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        assert!(Arc::ptr_eq(&source, &self.old));
        pose.prepare(0)?;
        pose.clear();
        Ok(Some(PoseOutcome {
            tracks: 0,
            ..Default::default()
        }))
    }
    fn sample_pose(
        &mut self,
        _: PoseRequest<'_>,
        _: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        panic!("sampling must use the retained old source");
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        _: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        panic!("metadata must use the retained old source");
    }
    fn animation_script(&mut self, _: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
        panic!("cleanup must use the retained old source");
    }
}
fn cleanup_program() -> Arc<[u8]> {
    let mut words = vec![
        0x01445645u32,
        0,
        0,
        0xb00000f0,
        0x100000f0,
        0x700000f0,
        0x80010220,
        1142,
        0,
        0x80010324,
        1142,
        1,
        5.0f32.to_bits(),
        0x80000314,
        0x110,
        53,
        0, // event0 read advances the shared engine RNG
        0x80000314,
        0xf10,
        52,
        7, // speed alias mutation
        0x80000110,
        (1 << 16) | 914,
        0,
    ]; // hunter alias mutation
    words[2] = words.len() as u32;
    words.extend([3, 3, 4, 5]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}
fn actor(world: &mut World, number: u32) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(
        number,
        0,
        crate::placement::character_file(number, GameBuild::Usa),
        0,
    )?
    else {
        panic!("fresh fixture actor");
    };
    Ok(id)
}
fn fixture() -> io::Result<(World, ActorId, ActorId, CleanupSource, Interpreter)> {
    fixture_for(1141)
}
fn fixture_for(number: u32) -> io::Result<(World, ActorId, ActorId, CleanupSource, Interpreter)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world, number)?;
    let hole = actor(&mut world, 1143)?;
    let later = actor(&mut world, 1144)?;
    world.actors.remove(hole);
    let mut assets = CleanupSource {
        old: Arc::from(b"Kods\0\0\0\0old".as_slice()),
        replacement: Arc::from(b"Kods\0\0\0\0new".as_slice()),
        script: cleanup_program(),
        script_reads: 0,
        fail_model: false,
        model_calls: 0,
    };
    // Seed the state immediately before LoadCheck: the replacement shared read
    // is ready while the actor still owns the old controller/source allocation.
    world.actors.get_mut(id).unwrap().shared_model_load = Some(0);
    assert!(world.load_shared_actor_animation(&mut assets, id, 3, 0x1402)?);
    world.prepare_pending_shared_model_reads(&mut assets)?;
    let entry = world.actors.get_mut(id).unwrap();
    entry.data_attached = true;
    entry.anim.set_data_attached();
    entry.animation.loaded_sources[3] = Some(assets.old.clone());
    entry
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            ..Default::default()
        })
        .unwrap();
    world
        .animation
        .resolve_actor_transition(&mut world.actors, &mut assets, id, 1.0, false)?;
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    crate::animation_script::seek_current(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .script
            .requires_stop_interpreter()
    );
    assert_eq!(assets.script_reads, 1);
    Ok((world, id, later, assets, interpreter))
}
fn assert_replaced(
    world: &World,
    id: ActorId,
    assets: &CleanupSource,
    interpreter: &Interpreter,
) -> ActorId {
    let created = world
        .actors
        .find(1142, 0)
        .expect("authored cleanup creates before LoadCheck returns");
    assert_eq!(world.actors.get(created).unwrap().anim.play_speed(), 5.0);
    let entry = world.actors.get(id).unwrap();
    assert!(Arc::ptr_eq(
        entry.animation.loaded_sources[3].as_ref().unwrap(),
        &assets.replacement
    ));
    assert!(entry.anim.running().is_none());
    assert!(!entry.animation.script.requires_stop_interpreter());
    assert_eq!(entry.shared_model_load, Some(0));
    // USA2814C8 releases the current selector even on this replacement tail. The incoming Arc was retained before that release.
    assert!(
        world
            .model_resources
            .animation(Key {
                character: 1141,
                selector: 0x1402
            })
            .is_none()
    );
    assert_eq!(interpreter.slots().len(), crate::interpreter::SLOT_COUNT);
    assert_eq!(
        assets.script_reads, 1,
        "StopScript executes retained script state without refetching"
    );
    created
}
#[test]
fn loadcheck_authored_cleanup_preserves_active_pointer_append_order_and_checkpoint()
-> io::Result<()> {
    let (mut world, id, later, mut assets, mut interpreter) = fixture()?;
    world.actors.begin_manager_run()?;
    assert_eq!(world.actors.next_manager_actor()?, Some(id));
    let saved = WorldState::capture(&world);
    let saved_interpreter = interpreter.transaction_snapshot();
    let mut traces = vec![];
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            interpreter = saved_interpreter.transaction_snapshot();
        }
        world.shared_model_load_check_actor_with_scripts(
            &mut assets,
            Some(&mut interpreter),
            id,
        )?;
        let created = assert_replaced(&world, id, &assets, &interpreter);
        let mut order = vec![];
        while let Some(next) = world.actors.next_manager_actor()? {
            order.push(next);
        }
        // Native initial empty pointer and appended pointer both address the
        // cleanup-created slot; this must not be collapsed into a sorted set.
        assert_eq!(order, vec![created, later, created]);
        traces.push((
            order,
            world.seeded_digest("loadcheck-authored-cleanup".into()),
            interpreter.slots_snapshot(),
        ));
        world.actors.finish_manager_run();
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}
#[test]
fn normal_loadcheck_stage_executes_authored_cleanup_with_live_interpreter() -> io::Result<()> {
    let (mut world, id, _, mut assets, mut interpreter) = fixture()?;
    world.equipment_loadcheck_stage_with_scripts(&mut assets, Some(&mut interpreter))?;
    assert_replaced(&world, id, &assets, &interpreter);
    assert!(!world.actors.manager_run_active());
    Ok(())
}
#[test]
fn source_null_pending_loadcheck_cancellation_keeps_selector() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world, 1141)?;
    let entry = world.actors.get_mut(id).unwrap();
    entry.shared_model_load = Some(1 << 5);
    entry.set_animation_slot(3, 0x1402);
    struct Empty;
    impl EventAssets for Empty {}
    world.shared_model_load_check_actor(&mut Empty, id)?;
    assert_eq!(world.actors.get(id).unwrap().shared_model_load, Some(0));
    assert_eq!(
        world.actors.get(id).unwrap().animation_slot(3),
        Some(0x1402)
    );
    Ok(())
}

#[test]
fn loadcheck_without_cleanup_interpreter_refuses_before_shared_release() -> io::Result<()> {
    let (mut world, id, _, mut assets, interpreter) = fixture()?;
    let before = world.seeded_digest("loadcheck-preflight".into());
    let slots = interpreter.slots_snapshot();
    let key = Key {
        character: 1141,
        selector: 0x1402,
    };
    assert_eq!(world.model_resources.animation(key).unwrap().references, 1);
    let error = world
        .shared_model_load_check_actor_with_scripts(&mut assets, None, id)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("private-script interpreter"));
    assert_eq!(world.model_resources.animation(key).unwrap().references, 1);
    assert_eq!(world.seeded_digest("loadcheck-preflight".into()), before);
    assert_eq!(interpreter.slots_snapshot(), slots);
    let entry = world.actors.get(id).unwrap();
    assert!(Arc::ptr_eq(
        entry.animation.loaded_sources[3].as_ref().unwrap(),
        &assets.old
    ));
    assert!(entry.animation.script.requires_stop_interpreter());
    assert_eq!(assets.script_reads, 1);
    assert!(world.actors.find(1142, 0).is_none());
    Ok(())
}

fn camp_fixture() -> io::Result<(World, ActorId, CleanupSource, Interpreter)> {
    let (mut world, id, _, assets, interpreter) = fixture_for(1)?;
    let mut parameters = vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES];
    for (item, model) in [(2usize, 1u16), (6, 3)] {
        parameters[item * 28..item * 28 + 2].copy_from_slice(&model.to_le_bytes());
        parameters[item * 28 + 0x14] = 2 << 4;
        parameters[item * 28 + 0x16] = 8;
    }
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-authored-cleanup".into(),
        parameters.into(),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    ready.state.config.set_current_character(1);
    let person = ready.state.people.get_mut(1).unwrap();
    person.set_armor_model(1);
    person.inventory.second[0] = crate::inventory::ItemInfo([2, 0, 1, 1]);
    person.inventory.second[1] = crate::inventory::ItemInfo([6, 0, 1, 0]);
    world.install_session_seed(ready.clone());
    world.equipment_character_created(id)?;
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.confirm());
    assert!(world.game_mode.menu.start_status_party(1, 0));
    assert!(world.game_mode.menu.start_status_personal(1));
    world.refresh_camp_presentations(None)?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 4;
    world.open_camp_equipment()?;
    let list = world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap();
    let selected = list.rows[..usize::from(list.count)]
        .iter()
        .position(|row| row.item == 6)
        .unwrap();
    list.selected = selected as u8;
    list.commit_pending = true;
    Ok((world, id, assets, interpreter))
}
fn interpreter_evidence(interpreter: &Interpreter) -> String {
    format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{}",
        interpreter.slots(),
        interpreter.flags.words(),
        interpreter.values.global,
        interpreter.random.state(),
        interpreter.context,
        interpreter.trace(),
        interpreter.opcode_counts(),
        interpreter.command_14_counts(),
        interpreter.tick(),
        interpreter.trace_dropped()
    )
}
#[test]
fn camp_armor_cleanup_success_preserves_real_interpreter_trace_and_aliases() -> io::Result<()> {
    let (mut world, id, mut assets, mut interpreter) = camp_fixture()?;
    let trace_before = interpreter.trace().to_vec();
    let random_before = interpreter.random.state();
    world.commit_camp_equipment_with_scripts(&mut assets, Some(&mut interpreter))?;
    assert_eq!(
        world
            .actors
            .get(world.actors.find(1142, 0).unwrap())
            .unwrap()
            .anim
            .play_speed(),
        5.0
    );
    assert!(
        !world
            .actors
            .get(id)
            .unwrap()
            .animation
            .script
            .requires_stop_interpreter()
    );
    assert!(interpreter.trace().starts_with(&trace_before));
    assert!(interpreter.trace().len() > trace_before.len());
    assert_ne!(interpreter.random.state(), random_before);
    assert_eq!(interpreter.values.global[52], 7);
    assert!(interpreter.flags.get(914));
    let seed = &world.session_seed.as_ref().unwrap().state;
    assert_eq!(seed.global_values[52], 7);
    assert!(seed.flags.get(914));
    assert_eq!(seed.people.get(1).unwrap().armor_model(), 3);
    assert!(world.game_mode.equipment_return_pending);
    assert_eq!(assets.model_calls, 1);
    assert_eq!(interpreter.slots().len(), crate::interpreter::SLOT_COUNT);
    Ok(())
}
#[test]
fn camp_armor_failure_after_authored_cleanup_restores_world_and_full_interpreter() -> io::Result<()>
{
    let (mut world, _, mut assets, mut interpreter) = camp_fixture()?;
    assets.fail_model = true;
    let world_before = world.seeded_digest("camp-authored-rollback".into());
    let saved = WorldState::capture(&world);
    let interpreter_before = interpreter_evidence(&interpreter);
    let error = world
        .commit_camp_equipment_with_scripts(&mut assets, Some(&mut interpreter))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("injected post-cleanup model admission failure")
    );
    assert_eq!(
        assets.model_calls, 1,
        "failure is after synchronous old-model detach"
    );
    assert_eq!(
        world.seeded_digest("camp-authored-rollback".into()),
        world_before
    );
    assert_eq!(world.model_resources, saved.model_resources);
    assert_eq!(world.equipment_lists, saved.equipment_lists);
    assert_eq!(interpreter_evidence(&interpreter), interpreter_before);
    assert!(world.actors.find(1142, 0).is_none());
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .equipment
            .unwrap()
            .commit_pending
    );
    Ok(())
}

fn global_cleanup_program(body: &[u32]) -> Arc<[u8]> {
    let mut words = vec![0x01445645u32, 0, 0, 0xb00000f0, 0x100000f0, 0x700000f0];
    words.extend_from_slice(body);
    words.push(0);
    words[2] = words.len() as u32;
    words.extend([3, 3, 4, 5]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}
fn global_slot(
    index: usize,
    mode: u8,
    character: u16,
    variant: u16,
    payload: Arc<[u8]>,
) -> crate::interpreter::ScriptSlot {
    let mut slot = crate::interpreter::ScriptSlot::empty(index);
    slot.defaults.status = mode;
    slot.defaults.character = character;
    slot.defaults.variant = variant;
    slot.script_number = 20 + index as u32;
    slot.cursor = crate::script::Cursor(Some(12));
    slot.payload = Some(payload);
    slot
}
#[test]
fn detach_bit2_stops_matching_global_modes_but_not_other_identity_or_private_record()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1141, 7, None, 0)? else {
        panic!("actor fixture");
    };
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let cleanup = global_cleanup_program(&[0x80000314, 0xf11, 80, 1]);
    let descriptions = [
        (2, 1141, 7),
        (4, 1141, 7),
        (12, 1141, 7),
        (13, 1141, 7),
        (3, 1141, 7),
        (14, 1141, 7),
        (2, 1141, 8),
        (4, 1142, 7),
    ];
    for (index, (mode, character, variant)) in descriptions.into_iter().enumerate() {
        *interpreter.slot_mut(index).unwrap() =
            global_slot(index, mode, character, variant, cleanup.clone());
    }
    let survivors = interpreter.slots()[4..8].to_vec();
    // The real dispatcher appends this matching mode2 record at48. Command21
    // requests bit2 detachment, then the private caller must resume its next
    // authored instruction. Searching beyond the48 globals would retire it.
    let words = [
        0x01445645u32,
        0,
        0,
        0x80010221,
        1141 | (7 << 16),
        4,
        0x80000314,
        0xf10,
        83,
        1,
        0x0000000f,
    ];
    let mut private = global_slot(
        crate::interpreter::SLOT_COUNT,
        2,
        1141,
        7,
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
    );
    struct Empty;
    impl EventAssets for Empty {}
    interpreter.step_animation(
        &mut WorldHost {
            world: &mut world,
            assets: &mut Empty,
        },
        &mut private,
    )?;
    assert_eq!(
        interpreter.values.global[80], 4,
        "all four matching authored cleanup blocks run"
    );
    assert_eq!(
        interpreter.values.global[83], 1,
        "private caller resumes after nested global stop"
    );
    assert!(
        private.live(),
        "appended private record is outside the native global search"
    );
    assert!(interpreter.slots()[..4].iter().all(|slot| !slot.live()));
    assert_eq!(&interpreter.slots()[4..8], survivors.as_slice());
    assert_eq!(interpreter.slots().len(), crate::interpreter::SLOT_COUNT);
    assert!(world.actors.get(id).is_some());
    Ok(())
}
#[test]
fn global_character_stop_searches_again_after_cleanup_creates_a_later_script() -> io::Result<()> {
    struct AuthoredAction {
        payload: Arc<[u8]>,
        reads: usize,
    }
    impl EventAssets for AuthoredAction {
        fn person_act_script(
            &mut self,
            character: u16,
            variant: u16,
            member: u8,
            script: Option<u32>,
        ) -> io::Result<Option<Arc<[u8]>>> {
            assert_eq!((character, variant, member, script), (1141, 7, 2, Some(9)));
            self.reads += 1;
            Ok(Some(self.payload.clone()))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1141, 7, None, 0)? else {
        panic!("actor fixture");
    };
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let mut assets = AuthoredAction {
        payload: global_cleanup_program(&[0x80000314, 0xf11, 80, 10]),
        reads: 0,
    };

    let first = global_cleanup_program(&[0x80020104, 9, 0x80000314, 0xf11, 80, 1]);
    *interpreter.slot_mut(0).unwrap() = global_slot(0, 2, 1141, 7, first);
    world.stop_character_for_detach_with_scripts(&mut assets, Some(&mut interpreter), id)?;
    assert_eq!(assets.reads, 1);
    assert_eq!(
        interpreter.values.global[80], 11,
        "later newly-created slot is visited by the live search"
    );
    assert!(interpreter.slots()[..2].iter().all(|slot| !slot.live()));
    assert_eq!(interpreter.opcode_counts()[0x04], 1);
    assert_eq!(interpreter.opcode_counts()[0x14], 2);
    Ok(())
}

#[test]
fn person_refresh_runs_global_then_private_then_include_cleanup() -> io::Result<()> {
    struct ScheduleSource;
    impl EventAssets for ScheduleSource {
        fn person_schedule_assets(
            &mut self,
        ) -> io::Result<Option<Arc<crate::person::ScheduleAssets>>> {
            Ok(Some(Arc::new(crate::person::ScheduleAssets::default())))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(owner) = world.actors.create(1, 0, None, 0)? else {
        panic!("owner");
    };
    let CreateOutcome::Created(include) = world.actors.create(1141, 7, None, 0)? else {
        panic!("include");
    };
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(9));
    *interpreter.slot_mut(0).unwrap() = global_slot(
        0,
        2,
        1,
        0,
        global_cleanup_program(&[0x80000314, 0xf10, 80, 1]),
    );
    *interpreter.slot_mut(1).unwrap() = global_slot(
        1,
        4,
        1141,
        7,
        global_cleanup_program(&[0x80000314, 0xf11, 80, 100]),
    );
    world.persons.initialized = true;
    world.persons.requested_refresh = true;
    let person = world.persons.get_mut(1).unwrap();
    person.includes[0] = 1141 | (7 << 16);
    person.schedule = Some(global_slot(
        48,
        15,
        1,
        0,
        global_cleanup_program(&[0x80000314, 0xf11, 80, 10]),
    ));
    let checkpoint = WorldState::capture(&world);
    let scheduler = interpreter.transaction_snapshot();
    let mut evidence = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            checkpoint.restore(&mut world)?;
            interpreter = scheduler.transaction_snapshot();
        }
        assert!(crate::person::run_selection(
            &mut world,
            &mut ScheduleSource,
            &mut interpreter
        )?);
        assert_eq!(
            interpreter.values.global[80], 111,
            "USA3837B8 global stop precedes383838 private stop and29C330 include deletion"
        );
        assert!(
            world.actors.get(owner).is_some(),
            "bit2 detaches without deleting the person"
        );
        assert!(world.actors.get(include).is_none());
        assert!(interpreter.slots()[..2].iter().all(|slot| !slot.live()));
        assert!(world.persons.get(1).unwrap().schedule.is_none());
        assert_eq!(world.persons.rebuild_stage, 2);
        evidence.push((
            world.seeded_digest("person-refresh-cleanup".into()),
            interpreter.slots_snapshot(),
            interpreter.values.global,
        ));
    }
    assert_eq!(
        evidence[0], evidence[1],
        "checkpoint replay repeats the same callbacks and state"
    );
    Ok(())
}
