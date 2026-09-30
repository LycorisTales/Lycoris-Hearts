use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    world::{NoAssets, PlaybackPolicy},
};

#[test]
fn precreation_preserves_noops_and_refuses_unowned_transitions() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (7, 0);
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    world.actors.get_mut(id).unwrap().set_animation_slot(3, 1);
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 0,
        script: 1,
    };
    let saved = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        for (slot, mode, unsupported) in [
            (3, 0, false),
            (8, 1, false),
            (2, 1, false),
            (3, 1, true),
            (3, 2, false),
            (3, 3, true),
        ] {
            let before = world.seeded_digest("precreate".into());
            let command = DecodedCommand {
                offset: 12,
                header: 0,
                opcode: 0x2b,
                argument: mode << 6,
                operand_count: 1,
                keep_going: false,
                operands: vec![slot],
            };
            let result =
                world.actor_semantics_command_with_values(&mut NoAssets, origin, &command, None);
            if unsupported {
                let error = result.expect_err("precreated controller ownership is required");
                assert!(error.to_string().contains("AM05"), "{error}");
            } else {
                result?;
            }
            assert_eq!(
                world.seeded_digest("precreate".into()),
                before,
                "refusal/no-op must preserve state"
            );
        }
    }
    Ok(())
}

#[test]
fn owned_mode1_equality_teardown_and_mode3_preserve_native_stop_scope() -> io::Result<()> {
    use crate::animation_driver::ClipAddress;
    use crate::animation_precreate::PrecreatedSourceTable;
    use crate::complement::{AnimationRequest, ClipFacts, SubAnimationData, SwitchArm};
    use std::sync::Arc;
    for mode in [0u8, 1, 3] {
        for (main_slot, sub_slot) in [(3, 3), (3, 4), (4, 3), (4, 4)] {
            let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
            world.slot_defaults = (7, 0);
            let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
                unreachable!()
            };
            let mut b = b"Kods".to_vec();
            b.extend_from_slice(&4u32.to_le_bytes());
            for entry in [0u32, u32::MAX, 0, u32::MAX] {
                b.extend_from_slice(&entry.to_le_bytes());
            }
            b.extend_from_slice(b"FAS\0");
            let source: Arc<[u8]> = b.into();
            let actor = world.actors.get_mut(id).unwrap();
            actor.data_attached = true;
            actor.anim.set_data_attached();
            actor.set_animation_slot(3, 1025);
            actor.set_animation_slot(4, 1026);
            actor.animation.precreated_sources[3] =
                Some(PrecreatedSourceTable::new(source.clone())?);
            actor
                .anim
                .set_animation(AnimationRequest {
                    slot: main_slot,
                    index: 1,
                    ..Default::default()
                })
                .unwrap();
            actor.anim.switch(
                SwitchArm::NothingRunning,
                &ClipFacts {
                    length: 20.0,
                    ..Default::default()
                },
                1.0,
            )?;
            let address = |slot| ClipAddress {
                disk: lycoris_core::DiskIndex(1),
                set: if slot == 3 { 1025 } else { 1026 },
                index: 1,
                slot,
            };
            actor.animation.clip = Some(address(main_slot));
            actor
                .animation
                .sub
                .set(
                    SubAnimationData {
                        slot: sub_slot,
                        index: 1,
                        ..Default::default()
                    },
                    20.0,
                    true,
                )
                .unwrap();
            actor.animation.sub_clip = Some(address(sub_slot));
            let crate::actors::CloneOutcome::Created(clone) =
                world.actors.create_clone(id, 0, 100, 0)?
            else {
                unreachable!()
            };
            let saved = WorldState::capture(&world);
            let before = world.seeded_digest("transition".into());
            let mut outcomes = vec![];
            for replay in 0..2 {
                if replay != 0 {
                    saved.restore(&mut world)?;
                }
                let command = DecodedCommand {
                    offset: 12,
                    header: 0,
                    opcode: 0x2b,
                    argument: mode << 6,
                    operand_count: 1,
                    keep_going: false,
                    operands: vec![3],
                };
                let result = world.actor_semantics_command_with_values(
                    &mut NoAssets,
                    RequestOrigin {
                        tick: 0,
                        slot: 0,
                        mode: 0,
                        script: 1,
                    },
                    &command,
                    None,
                );
                if mode != 1 && sub_slot == 3 {
                    assert!(result.unwrap_err().to_string().contains("AM05"));
                    assert_eq!(
                        world.seeded_digest("transition".into()),
                        before,
                        "unqualified cached-sub deletion must not partially stop main"
                    );
                    continue;
                }
                result?;
                let actor = world.actors.get(id).unwrap();
                let main_stopped = mode != 1 && main_slot == 3;
                let sub_stopped = mode != 1 && sub_slot == 3;
                assert_eq!(actor.anim.running().is_none(), main_stopped);
                assert_eq!(actor.animation.sub.running().is_none(), sub_stopped);
                let copy = &world.actors.get(clone).unwrap().animation;
                assert_eq!(copy.clip.is_none(), main_stopped);
                assert_eq!(copy.sub_clip.is_none(), sub_stopped);
                assert_eq!(actor.animation.precreated_sources[3].is_none(), mode == 0);
                if let Some(table) = actor.animation.precreated_sources[3].as_ref() {
                    assert!(Arc::ptr_eq(table.source(), &source));
                    assert_eq!(table.rows(), &[Some(24), Some(24)]);
                }
                let digest = world.seeded_digest("transition".into());
                if mode == 1 {
                    assert_eq!(digest, before, "same mode must not stop or rebuild");
                }
                outcomes.push(digest);
                // Mode0->0 is an early no-op even if playback in this slot
                // is subsequently armed (no table to release).
                if mode == 0 {
                    let actor = world.actors.get_mut(id).unwrap();
                    actor.anim.stop();
                    actor
                        .anim
                        .set_animation(AnimationRequest {
                            slot: 3,
                            index: 1,
                            ..Default::default()
                        })
                        .unwrap();
                    actor.anim.switch(
                        SwitchArm::NothingRunning,
                        &ClipFacts {
                            length: 20.0,
                            ..Default::default()
                        },
                        1.0,
                    )?;
                    world.actor_semantics_command_with_values(
                        &mut NoAssets,
                        RequestOrigin {
                            tick: 0,
                            slot: 0,
                            mode: 0,
                            script: 1,
                        },
                        &command,
                        None,
                    )?;
                    assert!(world.actors.get(id).unwrap().anim.running().is_some());
                }
            }
            if !outcomes.is_empty() {
                assert_eq!(outcomes[0], outcomes[1]);
            }
        }
    }
    Ok(())
}

#[test]
fn mode1_constructs_loaded_rows_and_handler_reset_preserves_slot_data() -> io::Result<()> {
    use crate::complement::{AnimationRequest, ClipFacts, SubAnimationData, SwitchArm};
    use std::sync::Arc;
    struct NoLookup;
    impl EventAssets for NoLookup {
        fn animation_set_source(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: u32,
        ) -> io::Result<Option<Arc<[u8]>>> {
            panic!("precreation must use the already loaded allocation");
        }
    }
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&5u32.to_le_bytes());
    for offset in [0u32, u32::MAX, 0, u32::MAX, u32::MAX] {
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let source: Arc<[u8]> = bytes.into();
    for handler in [false, true] {
        for mode in [1u8, 3] {
            for main_slot in [3u8, 4] {
                let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
                world.slot_defaults = (7, 0);
                let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
                    unreachable!()
                };
                let actor = world.actors.get_mut(id).unwrap();
                actor.data_attached = true;
                if handler {
                    actor.anim.set_data_attached();
                }
                actor.set_animation_slot(3, 1025);
                actor.set_animation_slot(4, 1026);
                actor.animation.loaded_sources[3] = Some(source.clone());
                actor
                    .anim
                    .set_animation(AnimationRequest {
                        slot: main_slot,
                        index: 1,
                        ..Default::default()
                    })
                    .unwrap();
                actor.anim.switch(
                    SwitchArm::NothingRunning,
                    &ClipFacts {
                        length: 20.0,
                        ..Default::default()
                    },
                    1.0,
                )?;
                actor
                    .animation
                    .sub
                    .set(
                        SubAnimationData {
                            slot: 3,
                            index: 1,
                            ..Default::default()
                        },
                        20.0,
                        true,
                    )
                    .unwrap();
                let saved = WorldState::capture(&world);
                let mut digests = vec![];
                for replay in 0..2 {
                    if replay != 0 {
                        saved.restore(&mut world)?;
                    }
                    let command = DecodedCommand {
                        offset: 12,
                        header: 0,
                        opcode: 0x2b,
                        argument: mode << 6,
                        operand_count: 1,
                        keep_going: false,
                        operands: vec![3],
                    };
                    world.actor_semantics_command_with_values(
                        &mut NoLookup,
                        RequestOrigin {
                            tick: 0,
                            slot: 0,
                            mode: 0,
                            script: 1,
                        },
                        &command,
                        None,
                    )?;
                    let actor = world.actors.get(id).unwrap();

                    assert_eq!(actor.anim.running().is_none(), handler && main_slot == 3);
                    assert!(actor.animation.sub.running().is_none());
                    let table = &actor.animation.precreated_sources[3];
                    assert_eq!(table.is_some(), handler && mode == 1);
                    if let Some(table) = table {
                        assert_eq!(table.rows(), &[Some(28), Some(28), None]);
                        assert!(Arc::ptr_eq(table.source(), &source));
                    }
                    digests.push(world.seeded_digest("constructed-mode1".into()));

                    let actor = world.actors.get_mut(id).unwrap();
                    actor.data_attached = false;
                    if handler && mode == 1 && main_slot == 3 {
                        actor
                            .anim
                            .set_animation(AnimationRequest {
                                slot: 3,
                                index: 1,
                                ..Default::default()
                            })
                            .unwrap();
                        actor.anim.switch(
                            SwitchArm::NothingRunning,
                            &ClipFacts {
                                length: 20.0,
                                ..Default::default()
                            },
                            1.0,
                        )?;
                    }
                    let attach = DecodedCommand {
                        offset: 16,
                        header: 0,
                        opcode: 0x22,
                        argument: 0,
                        operand_count: 0,
                        keep_going: false,
                        operands: vec![],
                    };
                    world.actor_semantics_command_with_values(
                        &mut NoLookup,
                        RequestOrigin {
                            tick: 0,
                            slot: 0,
                            mode: 0,
                            script: 1,
                        },
                        &attach,
                        None,
                    )?;
                    let actor = world.actors.get(id).unwrap();
                    assert!(
                        actor
                            .animation
                            .precreated_sources
                            .iter()
                            .all(Option::is_none)
                    );
                    assert!(Arc::ptr_eq(
                        actor.animation.loaded_sources[3].as_ref().unwrap(),
                        &source
                    ));
                    assert_eq!(actor.animation_slot(3), Some(1025));

                    assert_eq!(actor.anim.running().is_none(), handler && main_slot == 3);
                    digests.push(world.seeded_digest("handler-reset".into()));
                }
                assert_eq!(&digests[..2], &digests[2..]);
            }
        }
    }
    Ok(())
}

#[test]
fn animation_load_retains_source_across_replacement_same_selector_and_restore() -> io::Result<()> {
    use crate::animation_driver::{ClipAddress, ResolvedClip};
    use crate::animation_precreate::PrecreatedSourceTable;
    use std::sync::Arc;
    struct Sources {
        current: Arc<[u8]>,
        loads: usize,
    }
    impl EventAssets for Sources {
        fn animation_set_source(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: u32,
        ) -> io::Result<Option<Arc<[u8]>>> {
            self.loads += 1;
            Ok(Some(self.current.clone()))
        }
        fn clip_facts_at(
            &mut self,
            _: ClipAddress,
            _: f32,
            _: bool,
        ) -> io::Result<Option<ResolvedClip>> {
            panic!("loaded source must not follow current address cache");
        }
        fn retained_clip_facts(
            &mut self,
            _: ClipAddress,
            source: Arc<[u8]>,
            _: f32,
            _: bool,
        ) -> io::Result<Option<ResolvedClip>> {
            Ok(Some(ResolvedClip {
                clip: crate::complement::ClipFacts {
                    length: f32::from(*source.last().unwrap()),
                    ..Default::default()
                },
                tracks: 0,
                root_track: None,
                root_rotation_track: None,
                last_key_frame: 0.0,
            }))
        }
    }
    let bytes = |marker: u8| -> Arc<[u8]> {
        let mut b = b"Kods".to_vec();
        b.extend_from_slice(&4u32.to_le_bytes());
        for offset in [0u32, u32::MAX, 0, u32::MAX] {
            b.extend_from_slice(&offset.to_le_bytes());
        }
        b.extend_from_slice(b"FAS\0");
        b.push(marker);
        b.into()
    };
    let first = bytes(20);
    let second = bytes(40);
    let mut assets = Sources {
        current: first.clone(),
        loads: 0,
    };
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (1141, 0);
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let baseline = world.actors.get(id).unwrap().animation.retained_bytes();
    let load = |world: &mut World, assets: &mut Sources, set: u32| -> io::Result<()> {
        let command = DecodedCommand {
            offset: 12,
            header: 0,
            opcode: 0x20,
            argument: 0,
            operand_count: 2,
            keep_going: false,
            operands: vec![1 << 5, set],
        };
        world.actor_semantics_command_with_values(
            assets,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 1,
            },
            &command,
            None,
        )
    };
    load(&mut world, &mut assets, 1025)?;
    assert_eq!(assets.loads, 1);
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.retained_bytes(), baseline + first.len());
    assert!(Arc::ptr_eq(
        actor.animation.loaded_sources[3].as_ref().unwrap(),
        &first
    ));
    let first_digest = world.seeded_digest("loaded-source".into());
    assets.current = second.clone();
    load(&mut world, &mut assets, 1025)?;
    assert_eq!(
        assets.loads, 1,
        "same selector returns before fetching replacement bytes"
    );
    assert_eq!(world.seeded_digest("loaded-source".into()), first_digest);
    let address = ClipAddress {
        disk: file.unwrap().disk,
        set: 1025,
        index: 1,
        slot: 3,
    };
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .controller_source(address)
            .facts(&mut assets, address, 0.0, false)?
            .unwrap()
            .clip
            .length,
        20.0
    );
    let saved = WorldState::capture(&world);
    let mut outcomes = vec![];
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let actor = world.actors.get_mut(id).unwrap();
        assert!(Arc::ptr_eq(
            actor.animation.loaded_sources[3].as_ref().unwrap(),
            &first
        ));
        actor.animation.precreated_sources[3] = Some(PrecreatedSourceTable::new(first.clone())?);
        load(&mut world, &mut assets, 1026)?;
        let actor = world.actors.get(id).unwrap();
        assert!(actor.animation.precreated_sources[3].is_none());
        assert!(Arc::ptr_eq(
            actor.animation.loaded_sources[3].as_ref().unwrap(),
            &second
        ));
        let address = ClipAddress {
            set: 1026,
            ..address
        };
        assert_eq!(
            actor
                .animation
                .controller_source(address)
                .facts(&mut assets, address, 0.0, false)?
                .unwrap()
                .clip
                .length,
            40.0
        );
        let digest = world.seeded_digest("loaded-source".into());
        assert_ne!(digest, first_digest);
        outcomes.push(digest);
        load(&mut world, &mut assets, 0)?;
        let actor = world.actors.get(id).unwrap();
        assert!(actor.animation.loaded_sources[3].is_none());
        assert_eq!(actor.animation.retained_bytes(), baseline);
    }
    assert_eq!(outcomes[0], outcomes[1]);
    saved.restore(&mut world)?;
    world.actors.get_mut(id).unwrap().data_attached = true;
    let crate::actors::CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 100, 0)?
    else {
        unreachable!()
    };
    assert!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .loaded_sources
            .iter()
            .all(Option::is_none)
    );
    Ok(())
}
