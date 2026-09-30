use super::*;

fn actor(actors: &mut ActorStore, number: u32, packed: u32, attached: bool) -> ActorId {
    let id = match actors.create(number, packed, None, 0) {
        Ok(crate::actors::CreateOutcome::Created(id)) => id,
        other => panic!("creation failed: {other:?}"),
    };
    if let Some(actor) = actors.get_mut(id) {
        actor.data_attached = attached;
    }
    id
}

#[test]
fn check_one_uses_the_exact_exemptions_and_empty_list_rule() {
    let mut actors = ActorStore::new();
    let entered = actor(&mut actors, 1, 0, true);
    let missing = actor(&mut actors, 2092, 0, true);
    let no_data = actor(&mut actors, 2093, 0, false);
    let exempt_id = actor(&mut actors, 4001, 0, true);
    let exempt_variant = actor(&mut actors, 2094, 0x100, true);
    let parented = actor(&mut actors, 2095, 0, true);
    if let Some(actor) = actors.get_mut(parented) {
        actor.attachment = Some(Attachment::CharacterBone {
            parent: entered,
            bone: [0; 16],
            transform: Default::default(),
        });
    }
    let mut manager = EventLeaveManager::default();
    manager.field_run(&mut actors, true);
    assert!(actors.iter().all(|actor| !actor.render.no_render));
    manager.add(1, 0);
    manager.field_run(&mut actors, true);
    assert!(
        actors
            .get(missing)
            .is_some_and(|actor| actor.render.no_render)
    );
    for id in [entered, no_data, exempt_id, exempt_variant, parented] {
        assert!(actors.get(id).is_some_and(|actor| !actor.render.no_render));
    }
}

#[test]
fn ownership_restoration_attach_hook_and_per_run_reassertion_match_manager() {
    let mut actors = ActorStore::new();
    let _entered = actor(&mut actors, 1, 0, true);
    let left = actor(&mut actors, 2215, 100, true);
    let script_hidden = actor(&mut actors, 2092, 0, true);
    if let Some(actor) = actors.get_mut(script_hidden) {
        actor.render.no_render = true;
    }
    let mut manager = EventLeaveManager::default();
    manager.add(1, 0);
    manager.field_run(&mut actors, true);
    assert!(actors.get(left).is_some_and(|actor| actor.render.no_render));
    assert_eq!(manager.slot_bits(usize::from(left.index)) & 0x23, 0x23);
    if let Some(actor) = actors.get_mut(left) {
        actor.render.no_render = false;
    }
    manager.character_run(&mut actors, 1.0);
    assert!(actors.get(left).is_some_and(|actor| actor.render.no_render));
    manager.enter_all(&mut actors);
    assert!(
        actors
            .get(left)
            .is_some_and(|actor| !actor.render.no_render)
    );
    assert!(
        actors
            .get(script_hidden)
            .is_some_and(|actor| actor.render.no_render)
    );

    manager.add(1, 0);
    manager.field_run(&mut actors, true);
    let late = actor(&mut actors, 2300, 0, true);
    manager.character_attach(&mut actors, late);
    assert!(actors.get(late).is_some_and(|actor| actor.render.no_render));
}

#[test]
fn the_enter_list_is_an_identity_store_a_live_character_is_not_required() {
    let mut actors = ActorStore::new();
    let lead = actor(&mut actors, 1, 0, true);
    let mut manager = EventLeaveManager::default();
    manager.script_list_write(&mut actors, 1, 0, false);

    manager.script_list_write(&mut actors, 3176, 0, false);
    manager.script_list_write(&mut actors, 3176, 1, false);
    manager.field_run(&mut actors, true);
    assert!(
        actors
            .get(lead)
            .is_some_and(|actor| !actor.render.no_render)
    );

    let held = actor(&mut actors, 3176, 0, true);
    let held_other = actor(&mut actors, 3176, 1, true);
    let unlisted = actor(&mut actors, 3177, 0, true);
    for id in [held, held_other, unlisted] {
        manager.character_attach(&mut actors, id);
    }
    manager.character_run(&mut actors, 1.0);
    for id in [held, held_other] {
        assert!(actors.get(id).is_some_and(|actor| !actor.render.no_render));
    }
    assert!(
        actors
            .get(unlisted)
            .is_some_and(|actor| actor.render.no_render)
    );

    manager.script_list_write(&mut actors, 3176, 1, true);
    manager.field_run(&mut actors, true);
    manager.character_run(&mut actors, 1.0);
    assert!(
        actors
            .get(held)
            .is_some_and(|actor| !actor.render.no_render)
    );
    assert!(
        actors
            .get(held_other)
            .is_some_and(|actor| actor.render.no_render)
    );
}

#[test]
fn a_parent_link_retires_a_stale_leave_before_a_script_show() {
    let mut actors = ActorStore::new();
    let parent = actor(&mut actors, 1, 0, true);
    let child = actor(&mut actors, 2074, 0, true);
    let mut manager = EventLeaveManager::default();
    manager.add(1, 0);
    manager.field_run(&mut actors, true);
    assert!(
        actors
            .get(child)
            .is_some_and(|actor| actor.render.no_render)
    );
    if let Some(actor) = actors.get_mut(child) {
        actor.attachment = Some(Attachment::CharacterBone {
            parent,
            bone: [0; 16],
            transform: Default::default(),
        });
    }
    manager.character_parent_changed(child, true);

    actors.set_no_render_with_children(child, false);
    manager.character_run(&mut actors, 1.0);
    assert!(
        actors
            .get(child)
            .is_some_and(|actor| !actor.render.no_render)
    );
}

#[test]
fn fade_mode_and_resolved_veto_wait_twelve_runs_before_leave() {
    let mut actors = ActorStore::new();
    let entered = actor(&mut actors, 1, 0, true);
    let left = actor(&mut actors, 2, 0, true);
    let mut manager = EventLeaveManager::default();
    manager.add(1, 0);
    manager.set_fade_mode(true);
    manager.field_run(&mut actors, true);
    assert!(
        actors
            .get(left)
            .is_some_and(|actor| !actor.render.no_render)
    );
    manager.character_run(&mut actors, 11.0);
    assert!(
        actors
            .get(left)
            .is_some_and(|actor| !actor.render.no_render)
    );
    manager.character_run(&mut actors, 1.0);
    assert!(actors.get(left).is_some_and(|actor| actor.render.no_render));

    let held = actor(&mut actors, 3, 0, true);
    if let Some(actor) = actors.get_mut(held) {
        actor.event_leave_hold = true;
    }
    manager.character_attach(&mut actors, held);
    assert!(
        actors
            .get(held)
            .is_some_and(|actor| !actor.render.no_render)
    );
    if let Some(actor) = actors.get_mut(held) {
        actor.event_leave_hold = false;
    }
    manager.field_run(&mut actors, true);
    manager.character_run(&mut actors, 12.0);
    assert!(actors.get(held).is_some_and(|actor| actor.render.no_render));
    assert!(
        actors
            .get(entered)
            .is_some_and(|actor| !actor.render.no_render)
    );
}
