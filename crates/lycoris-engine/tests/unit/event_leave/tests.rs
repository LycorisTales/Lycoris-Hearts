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
