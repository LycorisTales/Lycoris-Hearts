use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    world::{NoAssets, PlaybackPolicy},
};

#[test]
fn precreation_without_attached_data_is_a_noop() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (7, 0);
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    // A set whose data never attached: PrecreateAnimationCtrl 28E3D8 returns
    // -1 before any stop, and Command_2b ignores it (2D2494).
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
        for (slot, mode) in [(3, 0), (8, 1), (2, 1), (3, 1), (3, 2), (3, 3)] {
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
            world.actor_semantics_command_with_values(&mut NoAssets, origin, &command, None)?;
            assert_eq!(
                world.seeded_digest("precreate".into()),
                before,
                "a no-op must preserve state"
            );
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

/// Slot 3 holds a mode1 table and the sub runs its row 1, as SetSubAnimation
/// leaves it when GetSafController (28C9B0) hands +0x304 the table's own row.
fn cached_sub_fixture() -> io::Result<(World, ActorId)> {
    use crate::{animation_precreate::PrecreatedSourceTable, complement::SubAnimationData};
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (7, 0);
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&4u32.to_le_bytes());
    for _ in 0..4 {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let source: std::sync::Arc<[u8]> = bytes.into();
    let mut table = PrecreatedSourceTable::new(source.clone())?;
    table.acquire(1, |_, _, _| Ok(true))?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.loaded_sources[3] = Some(source);
    actor.animation.precreated_sources[3] = Some(table);
    actor.animation.sub.set(
        SubAnimationData {
            slot: 3,
            index: 1,
            ..Default::default()
        },
        20.0,
        true,
    )?;
    Ok((world, id))
}

fn command_2b(world: &mut World, slot: u32, mode: u8) -> io::Result<()> {
    let command = DecodedCommand {
        offset: 12,
        header: 0,
        opcode: 0x2b,
        argument: mode << 6,
        operand_count: 1,
        keep_going: false,
        operands: vec![slot],
    };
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
    )
}

#[test]
fn mode3_stops_cached_sub_and_keeps_its_freed_row() -> io::Result<()> {
    use crate::animation_precreate::PrecreatedRowState;
    let (mut world, id) = cached_sub_fixture()?;
    // 28E440 StopSubAnimation frees the row; 28E4DC returns before any table
    // work, so the slot keeps mode 1 and the table still names the row.
    command_2b(&mut world, 3, 3)?;
    let actor = world.actors.get(id).unwrap();
    assert!(actor.animation.sub.running().is_none());
    assert_eq!(actor.animation.precreated_mode(3), Some(1));
    assert_eq!(
        actor.animation.precreated_row_state(3, 1),
        Some(PrecreatedRowState::Deleted)
    );
    assert_eq!(
        actor.animation.precreated_row_state(3, 0),
        Some(PrecreatedRowState::Bare)
    );
    assert!(actor.animation.loaded_sources[3].is_some());
    let before = world.seeded_digest("mode3".into());
    command_2b(&mut world, 3, 3)?;
    assert_eq!(
        world.seeded_digest("mode3".into()),
        before,
        "with nothing playing, mode 3 only stops"
    );
    Ok(())
}

#[test]
fn mode0_deleting_the_cached_sub_row_it_just_freed_jumps_to_zero() -> io::Result<()> {
    use crate::animation_precreate::PrecreatedRowState;
    let (mut world, id) = cached_sub_fixture()?;
    let error = command_2b(&mut world, 3, 0).unwrap_err();
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
        .expect("accuracy stop");
    assert_eq!(fault.finding, "AM05");
    assert_eq!(fault.opcode, Some(0x2b));
    assert!(fault.form.contains("address 0"), "{fault}");
    let actor = world.actors.get(id).unwrap();
    assert!(actor.animation.sub.running().is_none());
    assert_eq!(
        actor.animation.precreated_row_state(3, 1),
        Some(PrecreatedRowState::Deleted)
    );
    Ok(())
}

#[test]
fn mode0_drops_a_table_whose_row_an_earlier_stop_freed() -> io::Result<()> {
    let (mut world, id) = cached_sub_fixture()?;
    // The freed row's memory may be reused by the time a later mode0 runs.
    let World {
        actors, animation, ..
    } = &mut world;
    assert!(animation.stop_sub_animation(actors, id));
    command_2b(&mut world, 3, 0)?;
    let actor = world.actors.get(id).unwrap();
    assert!(actor.animation.precreated_sources[3].is_none());
    assert!(actor.animation.loaded_sources[3].is_some());
    Ok(())
}

#[test]
fn mode1_rebuilds_a_table_its_stop_callback_dropped() -> io::Result<()> {
    use crate::animation_precreate::PrecreatedRowState;
    let (mut world, id) = cached_sub_fixture()?;
    let actor = world.actors.get_mut(id).unwrap();
    let source = actor.animation.loaded_sources[3].clone().unwrap();
    // A nested mode 0 (28E4C8..28E4D4) leaves the slot with data and no table.
    actor.animation.precreated_sources[3] = None;
    let rebuilt = world.precreate_dropped_table(id, 3, source.clone())?;
    assert_eq!(rebuilt, Some(true));
    // 28E710 stores mode 1; with no 0x80 bit every row stays bare.
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.precreated_mode(3), Some(1));
    for row in 0..2 {
        assert_eq!(
            actor.animation.precreated_row_state(3, row),
            Some(PrecreatedRowState::Bare)
        );
    }
    // A table the callback rebuilt itself is the caller's to handle.
    assert_eq!(world.precreate_dropped_table(id, 3, source.clone())?, None);
    // Replaced data: the earlier pointer no longer names the slot's bytes.
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.precreated_sources[3] = None;
    let replaced: std::sync::Arc<[u8]> = source.to_vec().into();
    actor.animation.loaded_sources[3] = Some(replaced);
    assert_eq!(world.precreate_dropped_table(id, 3, source)?, None);
    let actor = world.actors.get(id).unwrap();
    assert!(actor.animation.precreated_sources[3].is_none());
    Ok(())
}
