use super::*;
use crate::{
    actors::CreateOutcome, character_display::CharacterWalk, complement::field_locomotion_plan,
    world::PlaybackPolicy,
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;
#[derive(Default)]
struct Assets {
    hits: usize,
    events: u32,
}
impl EventAssets for Assets {
    fn field_action_present(
        &mut self,
        _disk: DiskIndex,
        _set: u32,
        motion: u8,
    ) -> io::Result<Option<bool>> {
        Ok(Some(motion == 8))
    }
    fn person_act_script_for_action(
        &mut self,
        _character: u16,
        _variant: u16,
        _action: u16,
        member: u8,
        _script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        assert_eq!(member, 5);
        self.hits += 1;
        Ok(Some(Arc::from(&b"EVD\x01"[..])))
    }
    fn ground_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
    ) -> io::Result<Option<crate::movement::GroundHit>> {
        Ok(Some(crate::movement::GroundHit {
            height: 0.,
            accepted: true,
            payload: 0,
            group: 0,
            land_event: self.events,
            camera_payload: 0,
        }))
    }
    fn map_script(&mut self, _map: u32, _script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(Arc::from(&b"EVD\x01"[..])))
    }
}
fn setup() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(hero) =
        world
            .actors
            .create(1, 0, crate::placement::character_file(1, GameBuild::Usa), 0)?
    else {
        panic!()
    };
    let actor = world.actors.get_mut(hero).unwrap();
    actor.data_attached = true;
    actor.animation_sets[0] = Some(0x400);
    Ok((world, hero))
}
#[test]
fn kick_request_does_not_dispatch_until_authored_contact() -> io::Result<()> {
    let (mut world, hero) = setup()?;
    let mut assets = Assets::default();
    assert!(world.run_field_kick(
        &mut assets,
        hero,
        Ps2PadState {
            connected: true,
            pressed: CROSS,
            ..Default::default()
        },
        false,
        None
    )?);
    assert!(world.pending_script_starts.is_empty());
    assert_eq!(assets.hits, 0);
    assert!(!world.actors.get(hero).unwrap().kick_contact);
    assert_eq!(
        world
            .actors
            .get(hero)
            .unwrap()
            .animation
            .field_immediate
            .unwrap()
            .1
            .resolution
            .motion,
        4
    );
    Ok(())
}
#[test]
fn same_run_kick_priority_rejects_lower_and_replaces_equal_or_higher() -> io::Result<()> {
    for (existing_priority, accepts) in [(6, false), (5, true), (4, true)] {
        let (mut world, hero) = setup()?;
        let mut assets = Assets::default();
        let press = Ps2PadState {
            connected: true,
            pressed: CROSS,
            ..Default::default()
        };
        assert!(world.run_field_kick(&mut assets, hero, press, false, None)?);
        let actor = world.actors.get_mut(hero).unwrap();
        let mut older = actor.animation.field_immediate.unwrap().1;
        older.resolution.motion = 2;
        older.resolution.index = 2;
        older.request.flags = 0x10;
        older.request.play_speed = 3.0;
        actor.animation.field_immediate = Some((existing_priority, older));
        // Both calls occur before a World Run clears the one-Run row.
        assert!(world.run_field_kick(&mut assets, hero, press, false, None)?);
        let (priority, row) = world
            .actors
            .get(hero)
            .unwrap()
            .animation
            .field_immediate
            .unwrap();
        assert_eq!(priority, if accepts { 5 } else { existing_priority });
        assert_eq!(
            (
                row.resolution.motion,
                row.resolution.index,
                row.request.flags,
                row.request.play_speed
            ),
            if accepts {
                (4, 8, 6, 1.0)
            } else {
                (2, 2, 0x10, 3.0)
            }
        );
    }
    Ok(())
}
#[test]
fn kick_contact_uses_native_target_flag_and_action_member() -> io::Result<()> {
    let (mut world, hero) = setup()?;
    let mut assets = Assets::default();
    let CreateOutcome::Created(target) = world.actors.create(264, 100, None, 0)? else {
        panic!()
    };
    let actor = world.actors.get_mut(target).unwrap();
    actor.data_attached = true;
    actor.placement.position.z = 60.;
    actor.action = Some(1);
    actor.floor.attribute = 0;
    actor.camera_walk = Some(CharacterWalk {
        height: 120.,
        radius: 20.,
        half_x: 0.,
        half_z: 0.,
        kind: 1,
        centre_x: 0.,
        centre_z: 0.,
    });
    assert!(!world.process_kick_contact(&mut assets, hero, None)?); // collision bit 6 absent
    world.actors.get_mut(target).unwrap().floor.attribute |= 0x40;
    assert!(world.process_kick_contact(&mut assets, hero, None)?);
    assert_eq!(assets.hits, 1);
    assert_eq!(world.pending_script_starts[0].mode, 12);
    Ok(())
}
#[test]
fn environment_contact_compares_each_current_land_event_byte() -> io::Result<()> {
    let (mut world, hero) = setup()?;
    world.map.displayed = Some(42);
    world.actors.get_mut(hero).unwrap().floor.land_event = 0x00030201;
    let mut assets = Assets {
        events: 0x00050201,
        ..Default::default()
    };
    assert!(world.process_kick_contact(&mut assets, hero, None)?);
    assert_eq!(world.pending_script_starts.len(), 1);
    assert_eq!(
        (
            world.pending_script_starts[0].mode,
            world.pending_script_starts[0].script
        ),
        (3, 5)
    );
    Ok(())
}
#[test]
fn successful_contact_is_consumed_once_and_empty_space_keeps_authored_window() -> io::Result<()> {
    use crate::complement::{AnimationRequest, ClipFacts, SwitchArm};
    let (mut world, hero) = setup()?;
    world.map.displayed = Some(42);
    let actor = world.actors.get_mut(hero).unwrap();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 8,
            behaviour: 1,
            repeats: 0,
            ..Default::default()
        })
        .map_err(|err| io::Error::other(format!("{err:?}")))?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 14.,
            ..Default::default()
        },
        1.,
    )?;
    actor.kick_contact = true;
    let mut assets = Assets::default();
    world.run_field_kick(&mut assets, hero, Ps2PadState::default(), false, None)?;
    assert!(
        world.actors.get(hero).unwrap().kick_contact,
        "empty space doesn't invent contact"
    );
    assets.events = 5;
    world.run_field_kick(&mut assets, hero, Ps2PadState::default(), false, None)?;
    assert!(!world.actors.get(hero).unwrap().kick_contact);
    assert_eq!(world.pending_script_starts.len(), 1);
    world.pending_script_starts.clear();
    world.run_field_kick(&mut assets, hero, Ps2PadState::default(), false, None)?;
    assert!(
        world.pending_script_starts.is_empty(),
        "same contact cannot dispatch twice"
    );
    Ok(())
}

#[test]
fn modal_owner_prevents_cross_from_starting_kick() -> io::Result<()> {
    let (mut world, hero) = setup()?;
    let mut assets = Assets::default();
    assert!(!world.run_field_kick(
        &mut assets,
        hero,
        Ps2PadState {
            connected: true,
            pressed: CROSS,
            ..Default::default()
        },
        true,
        None
    )?);
    assert!(
        world
            .actors
            .get(hero)
            .unwrap()
            .animation
            .field_immediate
            .is_none()
    );
    Ok(())
}
#[test]
fn native_kick_finishes_into_idle_without_restarting_on_held_input() {
    assert_eq!(
        field_locomotion_plan(1, 0, 4, 0, 6, 0, 0, false)
            .unwrap()
            .row
            .start_motion,
        8
    );
    assert!(field_locomotion_plan(8, 0, 1, 0, 6, 0, 0, false).is_none());
    assert_eq!(
        field_locomotion_plan(8, 0, 1, 0, 6, 0, 0, true)
            .unwrap()
            .row
            .start_motion,
        1
    );
}
#[test]
fn reaction_and_talk_use_native_field_successors() {
    assert_eq!(
        field_locomotion_plan(1, 0, 5, 0, 5, 0, 0, false)
            .unwrap()
            .row
            .start_motion,
        9
    );
    assert!(field_locomotion_plan(9, 0, 1, 0, 6, 0, 0, false).is_none());
    assert_eq!(
        field_locomotion_plan(9, 0, 1, 0, 6, 0, 0, true)
            .unwrap()
            .row
            .start_motion,
        1
    );
    assert_eq!(
        field_locomotion_plan(1, 0, 6, 0, 6, 0, 0, false)
            .unwrap()
            .row
            .start_motion,
        10
    );
    assert_eq!(
        field_locomotion_plan(10, 0, 1, 0, 6, 0, 0, false)
            .unwrap()
            .row
            .start_motion,
        1
    );
}

#[test]
fn kick_volume_rejects_behind_high_and_inside_segments() {
    let volume = WalkVolume {
        centre_x: 0.,
        centre_z: 0.,
        height: 100.,
        radius: 20.,
        half_x: 0.,
        half_z: 0.,
        box_shape: false,
    };
    assert!(kick_hits([0.; 3], 0., [0., 0., 60.], 0., volume));
    assert!(!kick_hits([0.; 3], 0., [0., 0., -60.], 0., volume));
    assert!(!kick_hits([0.; 3], 0., [0., 150., 60.], 0., volume));
    assert!(!line_circle([0., 0.], [1., 0.], [0., 0.], 20.));
}

struct KickEffectAssets {
    source_owned: bool,
    model_present: bool,
    animation_present: bool,
    metadata_prepared: Option<bool>,
}
impl EventAssets for KickEffectAssets {
    fn prepare_script_resource_metadata(&mut self) -> io::Result<()> {
        if let Some(prepared) = &mut self.metadata_prepared {
            *prepared = true;
        }
        Ok(())
    }
    fn character_file_source_owned(&self) -> bool {
        self.source_owned
    }
    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        selector: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        assert_ne!(
            self.metadata_prepared,
            Some(false),
            "common source admission must prepare its index first"
        );
        assert_eq!(character, 4013);
        assert_eq!(selector, 1);
        let present = match kind {
            0 => self.model_present,
            5 => self.animation_present,
            6 => true, // Native model-linked slot7 allocation.
            _ => false,
        };
        Ok(present.then_some(crate::character_files::SourceSpan {
            disk: 2139,
            offset: 0,
            length: 16,
        }))
    }
    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        Ok(Some(Arc::new((
            vec![*b"FootBox_R1\0\0\0\0\0\0"],
            vec![crate::dynamics::NodeChannels {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                scale: [1.; 3],
                pivot: crate::dynamics::IDENTITY,
                runtime_root: false,
            }],
            vec![None],
            vec![0],
        ))))
    }
}

#[test]
fn playtest3_field_effect_common_preload_exit_preserves_private_references() -> io::Result<()> {
    use crate::model_resources::{Key, SourceLocator};
    let (mut world, hero) = setup()?;
    let mut assets = KickEffectAssets {
        source_owned: true,
        model_present: true,
        animation_present: true,
        metadata_prepared: Some(false),
    };
    let model = Key {
        character: 4013,
        selector: 1,
    };
    let animation = Key {
        character: 4013,
        selector: 0x1401,
    };
    world.initialize_field_effect_resources(&mut assets)?;
    assert_eq!(assets.metadata_prepared, Some(true));
    world.initialize_field_effect_resources(&mut assets)?;
    assert_eq!(
        world.model_resources.model(model).unwrap().references,
        0x8000_0000
    );
    assert_eq!(
        world
            .model_resources
            .animation(animation)
            .unwrap()
            .references,
        0x8000_0000
    );

    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    // A private helper can still fail before the common source develops.
    // Its DeleteCharacter clears counted references, keeping the native
    // permanent owner intact for the next SceneAfter and later contacts.
    world.play_field_kick_effect(&mut assets, hero, 8, Some(&mut interpreter))?;
    assert!(!world.actors.iter().any(|actor| actor.number == 4013));
    assert_eq!(
        world.model_resources.model(model).unwrap().references,
        0x8000_0000
    );
    assert_eq!(
        world
            .model_resources
            .animation(animation)
            .unwrap()
            .references,
        0x8000_0000
    );

    {
        let mut locator = SourceLocator {
            assets: &mut assets,
            packing: &world.packing_files,
        };
        world
            .model_resources
            .load_model(model, 0, 1, &mut locator)?;
        world
            .model_resources
            .load_animation(animation, 1, false, None, &mut locator)?;
    }
    world.field_active = true;
    let admitted = world.model_resources.clone();
    world.initialize_field_effect_resources(&mut assets)?;
    assert_eq!(
        world.model_resources, admitted,
        "an existing field task cannot repeat Initialize"
    );
    world.exit_field_effect_resources();
    assert_eq!(world.model_resources.model(model).unwrap().references, 1);
    assert_eq!(
        world
            .model_resources
            .animation(animation)
            .unwrap()
            .references,
        1
    );
    world.model_resources.release_model(model, 1);
    world.model_resources.release_animation(animation, 1);
    assert!(world.model_resources.model(model).is_none());
    assert!(world.model_resources.animation(animation).is_none());
    Ok(())
}

#[test]
fn playtest3_failed_kick_effect_admission_preserves_every_contact_cue() -> io::Result<()> {
    use crate::model_resources::Key;
    // Model refusal, animation refusal and pending-model AttachData refusal
    // share CreateChrEffect's native deletion arm. Each must allow the next
    // contact to reach Sound50; an unattached actor cannot become a duplicate.
    for (model_present, animation_present) in [(false, false), (true, false), (true, true)] {
        let (mut world, hero) = setup()?;
        let mut assets = KickEffectAssets {
            source_owned: true,
            model_present,
            animation_present,
            metadata_prepared: None,
        };
        let mut interpreter = crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(17),
        );
        for contacts in 1..=2 {
            world.play_field_kick_effect(&mut assets, hero, 8, Some(&mut interpreter))?;
            assert!(!world.actors.iter().any(|actor| actor.number == 4013));
            assert_eq!(world.audio_requests.len(), contacts);
            assert!(matches!(
                world.audio_requests.last().unwrap().kind,
                AudioRequestKind::SePlay {
                    bank: 0,
                    id: 50,
                    packed: 0x8000_0000,
                    positional: true,
                    params: SeParams {
                        p6: 0x30,
                        p7: 0x40,
                        ..
                    },
                    ..
                }
            ));
            assert!(
                world
                    .model_resources
                    .model(Key {
                        character: 4013,
                        selector: 1
                    })
                    .is_none()
            );
            for selector in [0x1401, 0x1801] {
                assert!(
                    world
                        .model_resources
                        .animation(Key {
                            character: 4013,
                            selector
                        })
                        .is_none()
                );
            }
        }
        assert_eq!(world.stats.actors_removed, 2);
    }
    Ok(())
}

#[test]
fn playtest3_live_kick_effect_keeps_native_duplicate_gate() -> io::Result<()> {
    use crate::{
        checkpoint::WorldState,
        complement::{ClipFacts, SwitchArm},
        life_controller::LifeCondition,
    };
    let (mut world, hero) = setup()?;
    let mut assets = KickEffectAssets {
        source_owned: false,
        model_present: true,
        animation_present: true,
        metadata_prepared: None,
    };
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    world.play_field_kick_effect(&mut assets, hero, 8, Some(&mut interpreter))?;
    let effect = world
        .actors
        .iter()
        .find(|actor| actor.number == 4013)
        .unwrap();
    assert!(effect.data_attached && effect.field_effect);
    assert_eq!(effect.packed & 0xffff_ff00, 0x0800_0100);
    let parked = effect.anim.next_parked().unwrap();
    assert_eq!(
        (parked.slot, parked.index, parked.behaviour, parked.repeats),
        (3, 1, 1, 0)
    );
    let effect_id = effect.id;
    let life = world.equipment_fades.life.get(effect_id).unwrap();
    assert_eq!(life.flags, 1);
    assert_eq!(
        life.conditions,
        [1, 0x80].map(|flags| LifeCondition {
            kind: 6,
            subkind: 0,
            flags,
            value: 4013 | ((effect.packed & 255) << 16),
        })
    );
    assert_eq!(world.audio_requests.len(), 1);
    world.play_field_kick_effect(&mut assets, hero, 8, Some(&mut interpreter))?;
    assert_eq!(
        world.audio_requests.len(),
        1,
        "live native duplicate suppresses another contact cue"
    );
    assert!(
        !world.character_life_run_timed(
            &mut assets,
            Some(&mut interpreter),
            effect_id,
            1. / 60.
        )?,
        "the queued native motion holds its life condition"
    );
    world.actors.get_mut(effect_id).unwrap().anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 9.,
            ..Default::default()
        },
        1.,
    )?;
    assert!(
        !world.character_life_run_timed(
            &mut assets,
            Some(&mut interpreter),
            effect_id,
            1. / 60.
        )?,
        "the running native effect motion holds its life condition"
    );
    let retained = WorldState::capture(&world);
    let retained_digest = world.seeded_digest("kick-life-retained".into());
    let mut endings = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            retained.restore(&mut world)?;
        }
        assert_eq!(
            world.seeded_digest("kick-life-retained".into()),
            retained_digest
        );
        // Native Main's normal Stop clears its current block and FINISHED.
        // The Life manager must observe the settled motion independently of
        // a completion bit that no longer survives to field control.
        world.actors.get_mut(effect_id).unwrap().anim.stop();
        assert_eq!(world.actors.get(effect_id).unwrap().anim.flags(), 0);
        assert!(world.character_life_run_timed(
            &mut assets,
            Some(&mut interpreter),
            effect_id,
            1. / 60.
        )?);
        assert!(world.actors.get(effect_id).is_none());
        assert!(world.equipment_fades.life.get(effect_id).is_none());
        world.play_field_kick_effect(&mut assets, hero, 8, Some(&mut interpreter))?;
        assert_eq!(
            world.audio_requests.len(),
            2,
            "released effect no longer suppresses a later contact"
        );
        endings.push(world.seeded_digest("kick-life-retained".into()));
    }
    assert_eq!(endings[0], endings[1]);
    Ok(())
}
