use crate::{
    animation_driver::ClipAddress,
    complement::{AnimationRequest, ClipFacts, SwitchArm},
};
use std::sync::Arc;

#[derive(Clone)]
struct CleanupAssets {
    script: Arc<[u8]>,
}
impl EventAssets for CleanupAssets {
    fn animation_script(&mut self, _: ClipAddress) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(self.script.clone()))
    }
}

fn cleanup_script(commands: &[u32]) -> Arc<[u8]> {
    // Frame0 yields. Stop must execute the real kind7 private cleanup marker;
    // the embedded D5 commands use the actor's actual private SCR_DATA context.
    let mut words = vec![0x0144_5645, 0, 0, 0xb000_00f0, 0x1000_00f0, 0x7000_00f0];
    words.extend_from_slice(commands);
    words.push(0);
    words[2] = words.len() as u32;
    words.extend([3, 3, 4, 5]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

fn prepare_freeze_callback(
    world: &mut World,
    interpreter: &mut Interpreter,
    actor: ActorId,
    commands: &[u32],
    model_change: bool,
) -> io::Result<CleanupAssets> {
    world.battle.managers_present = true;
    install(world, interpreter, actor, 3, (-1.0f32).to_bits())?;
    let control = world
        .battle
        .ailments
        .get_mut(&actor)
        .ok_or_else(|| io::Error::other("freeze fixture control not admitted"))?;
    assert_ne!(control.incarnation, 0);
    control.stage = if model_change { 2 } else { 1 };
    control.elapsed = 42.0;
    control.snow_face_pending = false;
    if model_change {
        control.model_changed = true;
    }
    let entry = world
        .actors
        .get_mut(actor)
        .ok_or_else(|| io::Error::other("freeze fixture actor absent"))?;
    entry.data_attached = true;
    entry.anim.set_data_attached();
    entry.anim.set_animation(AnimationRequest {
        index: 1,
        slot: 3,
        ..Default::default()
    })?;
    entry.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 100.0,
            ..Default::default()
        },
        1.0,
    )?;
    entry.animation.clip = Some(ClipAddress {
        disk: lycoris_core::DiskIndex(1),
        set: 3 << 10,
        index: 1,
        slot: 3,
    });
    entry.animation.switches = 1;
    entry.animation.direct_motion_count = 1;
    let mut assets = CleanupAssets {
        script: cleanup_script(commands),
    };
    crate::animation_script::seek_current(world, &mut assets, interpreter, actor, 1.0)?;
    assert!(
        world
            .actors
            .get(actor)
            .and_then(|entry| entry.animation.script.current_slot())
            .is_some_and(|slot| slot.cursor.0.is_some_and(|cursor| cursor != 0))
    );
    Ok(assets)
}

#[test]
fn onset_and_model_callbacks_cure_the_live_control_without_resurrection() -> io::Result<()> {
    for model_change in [false, true] {
        let (mut world, mut interpreter) = timer_world();
        let actor = id(1);
        let mut assets = prepare_freeze_callback(
            &mut world,
            &mut interpreter,
            actor,
            &[0x8080_01d5, 3], // Abort3: its real Finish invokes SetQueerState(0).
            model_change,
        )?;
        let old_identity = world.battle.ailments[&actor].incarnation;
        let before_requests = world.audio_requests.len();
        world.battle_ailment_run(&mut assets, &mut interpreter, actor, 1.0)?;
        assert_eq!(world.battle.character(actor).unwrap().ailment, 0);
        assert!(!world.battle.ailments.contains_key(&actor));
        assert!(
            !world
                .battle
                .effects
                .contains(world.battle_effect_identity(actor)?, 3, 0xfff)
        );
        assert_eq!(world.battle.ailment_incarnation, old_identity);
        assert_eq!(
            world.audio_requests[before_requests..]
                .iter()
                .filter(|request| matches!(
                    &request.kind,
                    audio::AudioRequestKind::SePlay {
                        bank: 0,
                        id: 0x53,
                        packed: 0x8000_0000,
                        ..
                    }
                ))
                .count(),
            1,
            "the actual old controller destructor publishes its cure sound once"
        );
        assert!(world.battle.progression.pending_effects.is_empty());
    }
    Ok(())
}

#[test]
fn same_ailment_replacement_in_cleanup_keeps_its_fresh_constructor_and_replays() -> io::Result<()> {
    for model_change in [false, true] {
        let (mut world, mut interpreter) = timer_world();
        let actor = id(1);
        let mut assets = prepare_freeze_callback(
            &mut world,
            &mut interpreter,
            actor,
            &[0x8080_01d5, 3, 0x8000_02d5, 3, (-1.0f32).to_bits()],
            model_change,
        )?;
        let old_identity = world.battle.ailments[&actor].incarnation;
        let saved = WorldState::capture(&world);
        let slots = interpreter.slots_snapshot();
        let random = interpreter.random.clone();
        let mut observed = Vec::new();
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                interpreter.restore_slots(slots.clone())?;
                interpreter.random = random.clone();
            }
            world.battle_ailment_run(&mut assets, &mut interpreter, actor, 1.0)?;
            let fresh = &world.battle.ailments[&actor];
            assert_eq!(world.battle.character(actor).unwrap().ailment, 3);
            assert_eq!(fresh.incarnation, old_identity + 1);
            assert_eq!(world.battle.ailment_incarnation, fresh.incarnation);
            assert_eq!(
                fresh.stage, 0,
                "the old Run cannot advance the replacement onset"
            );
            assert_eq!(
                fresh.elapsed, 0.0,
                "base elapsed belongs to the old pointer"
            );
            assert_eq!(world.battle.character(actor).unwrap().ailment_elapsed, 0.0);
            assert!(!fresh.model_changed);
            assert!(
                fresh.snow_face_pending,
                "the replacement owns its new visual latch"
            );
            assert!(
                world
                    .battle
                    .effects
                    .contains(world.battle_effect_identity(actor)?, 3, 0xfff)
            );
            assert!(world.battle.progression.pending_effects.is_empty());
            observed.push((
                world.seeded_digest("ailment cleanup replacement".into()),
                interpreter.random.state(),
            ));
        }
        assert_eq!(observed[0], observed[1]);
    }
    Ok(())
}

#[test]
fn rejected_same_ailment_cleanup_keeps_the_current_controller_and_finishes_its_run()
-> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    let mut assets = prepare_freeze_callback(
        &mut world,
        &mut interpreter,
        actor,
        &[0x8000_02d5, 3, (-1.0f32).to_bits()],
        false,
    )?;
    let identity = world.battle.ailments[&actor].incarnation;
    let rng = interpreter.random.state();
    world.battle_ailment_run(&mut assets, &mut interpreter, actor, 1.0)?;
    let control = &world.battle.ailments[&actor];
    assert_eq!(control.incarnation, identity);
    assert_eq!(control.stage, 2);
    assert_eq!(control.elapsed, 43.0);
    assert_eq!(world.battle.character(actor).unwrap().ailment_elapsed, 43.0);
    assert_eq!(interpreter.random.state(), rng);
    Ok(())
}

#[test]
fn controller_identity_and_allocator_are_retained_even_when_the_class_is_identical()
-> io::Result<()> {
    let (mut world, mut interpreter) = timer_world();
    let actor = id(1);
    install(&mut world, &mut interpreter, actor, 6, (-1.0f32).to_bits())?;
    let original = world.seeded_digest("ailment identity".into());
    let saved = WorldState::capture(&world);
    let counter = world.battle.ailment_incarnation;
    world.battle.ailment_incarnation += 1;
    assert_ne!(world.seeded_digest("ailment identity".into()), original);
    saved.restore(&mut world)?;
    assert_eq!(world.battle.ailment_incarnation, counter);
    world.battle.ailments.get_mut(&actor).unwrap().incarnation += 1;
    assert_ne!(world.seeded_digest("ailment identity".into()), original);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("ailment identity".into()), original);
    let before = world.battle.ailments[&actor].incarnation;
    world.battle_initialize_ailment_control(
        &mut NoAssets,
        actor,
        6,
        true,
        &mut interpreter.random,
    )?;
    assert_eq!(world.battle.ailments[&actor].incarnation, before + 1);
    Ok(())
}
