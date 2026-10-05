use super::{LOADING_BIT_BACKGROUND, LOADING_BITS, LoadingWaits, loading_bit};

#[test]
fn global_primitive_and_dialogue_queues_are_queried_outside_battle() {
    let mut world =
        crate::world::World::new_session(lycoris_core::GameBuild::Usa, Default::default());
    assert!(!world.battle.active());
    assert!(!super::dialogue_loading(&world));
    assert!(!super::textures_loading(&world));
    assert!(!super::pafs_loading(&world));
    world.application.request_talk_primitive();
    assert!(
        super::dialogue_loading(&world),
        "CTalk(-1) includes actual PAF3"
    );
    assert!(super::pafs_loading(&world));
    world.application.invalidate_talk_primitive();
    world.battle.sources.pafs.insert(3, 2);
    world
        .battle
        .sources
        .textures
        .insert(8, (0, 28, 0xffff, false));
    world.battle.sources.ready_pafs.insert(99);
    world.battle.sources.ready_textures.insert(99);
    assert!(super::dialogue_loading(&world));
    assert!(
        super::pafs_loading(&world),
        "unrelated ready row does not complete requested PAF"
    );
    assert!(super::textures_loading(&world));
    world.battle.sources.ready_pafs.insert(3);
    world.battle.sources.ready_textures.insert(8);
    assert!(!super::dialogue_loading(&world));
    assert!(!super::pafs_loading(&world));
    assert!(!super::textures_loading(&world));
}

#[test]
fn animation_attachment_mask_includes_all_eight_slots_but_not_model_or_action() {
    let mut world =
        crate::world::World::new_session(lycoris_core::GameBuild::Usa, Default::default());
    let crate::actors::CreateOutcome::Created(actor) = world.actors.create(1, 0, None, 0).unwrap()
    else {
        panic!("actor required");
    };
    for slot in 0..8 {
        world.actors.get_mut(actor).unwrap().shared_model_load = Some(1 << (slot + 2));
        assert!(super::animations_loading(&world), "slot{slot}");
    }
    for flags in [0, 1, 2, 0x0400, 0x0800, 0xfc00] {
        world.actors.get_mut(actor).unwrap().shared_model_load = Some(flags);
        assert!(!super::animations_loading(&world), "flags{flags:#x}");
    }
}

#[test]
fn animation_loading_checks_linked_equipment_by_identity_with_full_load_mask() {
    let mut world =
        crate::world::World::new_session(lycoris_core::GameBuild::Usa, Default::default());
    let crate::actors::CreateOutcome::Created(equipment) =
        world.actors.create(2001, (304 << 8) | 7, None, 0).unwrap()
    else {
        panic!("equipment required");
    };
    world.actors.get_mut(equipment).unwrap().shared_model_load = Some(1);
    assert!(!super::animations_loading(&world), "no live person owner");
    let crate::actors::CreateOutcome::Created(person) =
        world.actors.create(304, 23, None, 0).unwrap()
    else {
        panic!("person required");
    };
    assert!(world.actors.get(equipment).unwrap().attachment.is_none());
    for flags in [1, 2, 0x200] {
        world.actors.get_mut(equipment).unwrap().shared_model_load = Some(flags);
        assert!(super::animations_loading(&world), "linked flags{flags:#x}");
    }
    world.actors.get_mut(equipment).unwrap().shared_model_load = Some(1);
    world.actors.get_mut(equipment).unwrap().packed = (305 << 8) | 7;
    assert!(!super::animations_loading(&world), "different packed owner");
    world.actors.get_mut(person).unwrap().number = 305;
    assert!(
        !super::animations_loading(&world),
        "305 is outside person range"
    );
    world.actors.get_mut(person).unwrap().number = 304;
    world.actors.get_mut(equipment).unwrap().packed = (304 << 8) | 255;
    assert!(
        super::animations_loading(&world),
        "low identity byte is ignored"
    );
    world.actors.get_mut(equipment).unwrap().shared_model_load = Some(0x400);
    assert!(!super::animations_loading(&world), "load mask ends at03FF");
    let action = crate::world::action_files::ActionBinding {
        key: crate::character_files::CharacterFileKey::action(2001, 1),
        pending: true,
    };
    world.action_bindings.insert(person, action);
    assert!(
        !super::animations_loading(&world),
        "person action alone is excluded"
    );
    world.action_bindings.insert(equipment, action);
    assert!(
        super::animations_loading(&world),
        "linked action bit1 holds"
    );
    world.action_bindings.get_mut(&equipment).unwrap().pending = false;
    assert!(
        !super::animations_loading(&world),
        "action attachment completed"
    );
}

#[test]
fn loading_bits_name_subsystems_and_reserved_entries() {
    assert_eq!(LOADING_BITS.len(), 16);
    assert_eq!(loading_bit(LOADING_BIT_BACKGROUND), "background");
    for bit in 11..=14u32 {
        assert_eq!(loading_bit(bit), "reserved (never clears)");
    }
    assert_eq!(loading_bit(15), "storage queue");
    assert_eq!(loading_bit(99), "undocumented");
}

/// A wait that holds for three Runs and then settles reports exactly three
/// held Runs, the tick it was installed on and the tick it settled.
#[test]
fn a_wait_counts_the_runs_it_cost_the_script() {
    let mut waits = LoadingWaits::default();
    let mut progress = crate::wait::LoadingProgress::default();
    for (held, tick) in (10..13u64).enumerate() {
        assert_eq!(progress.held_runs as usize, held);
        waits.record_wait(&mut progress, tick, 0x0418, 0x0418, 0, 0);
    }
    waits.record_wait(&mut progress, 13, 0x0418, 0, 0, 0x0418);
    let wait = &waits.waits()[0];
    assert_eq!(wait.hold_runs, 3);
    assert_eq!(wait.first_tick, 10);
    assert_eq!(wait.settled_tick, Some(13));
    assert_eq!(wait.policy_settled_bits, 0x0418);
    assert_eq!(waits.hold_runs, 3);
    assert_eq!(waits.checks, 4);
    // A later wait on the same mask opens a new row.
    progress = Default::default();
    waits.record_wait(&mut progress, 40, 0x0418, 0, 0, 0x0418);
    assert_eq!(waits.waits().len(), 2);
    assert_eq!(waits.waits()[1].first_tick, 40);
}

#[test]
fn an_empty_mask_opens_no_row() {
    let mut waits = LoadingWaits::default();
    let mut progress = crate::wait::LoadingProgress::default();
    waits.record_wait(&mut progress, 1, 0, 0, 0, 0);
    assert!(waits.waits().is_empty());
    assert_eq!(waits.checks, 1);
}

#[test]
fn title_sound_observation_never_overrides_a_present_unqualified_controller() {
    let mut world =
        crate::world::World::new_session(lycoris_core::GameBuild::Usa, Default::default());
    assert_eq!(super::sound_loading(&world), None);
    world.audio.title_sound_observation = Some([false, false, false].into());
    assert_eq!(super::sound_loading(&world), Some(false));
    world.audio.native_bgm = Some(
        crate::bgm_control::BgmController::new(
            crate::bgm_control::QualifiedBgmInit::usa_small_ring(true),
        )
        .unwrap(),
    );
    assert!(
        !world.audio.native_bgm.as_ref().unwrap().has_native_sound(),
        "this fixture intentionally has no native sound qualification"
    );
    assert_eq!(
        super::sound_loading(&world),
        None,
        "an unrelated observation cannot turn unknown owner state into idle"
    );
}
