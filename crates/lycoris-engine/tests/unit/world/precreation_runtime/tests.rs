use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::{
        ColourControllerTrack, ColourDestination, ColourModelLayout, ColourModelNode,
        ColourObjectId, ControllerChannel,
    },
    animation_precreate::PrecreatedRowState,
    checkpoint::WorldState,
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;
use std::sync::Arc;

struct OriginalShape;
impl EventAssets for OriginalShape {
    fn retained_clip_facts(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
        _: f32,
        had_controller: bool,
    ) -> io::Result<Option<crate::animation_driver::ResolvedClip>> {
        use crate::{animation_driver::ResolvedClip, complement::ClipFacts};
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 20.0,
                had_controller,
                ..Default::default()
            },
            tracks: 1,
            root_track: None,
            root_rotation_track: None,
            last_key_frame: 20.0,
        }))
    }
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<ColourModelLayout>>> {
        let mut name = [0; 16];
        name[..4].copy_from_slice(b"Same");
        let object = ColourObjectId {
            tree_offset: 0,
            node: 0,
        };
        Ok(Some(Arc::new(ColourModelLayout {
            nodes: vec![ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name,
                name_hash: 390,
                object,
                destination: ColourDestination::Mesh(object),
            }],
        })))
    }
    fn retained_animation_binding_tracks(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        let mut name = [0; 16];
        name[..4].copy_from_slice(b"Same");
        Ok(Some(vec![ColourControllerTrack {
            name,
            name_hash: 390,
            lookup_name: true,
            channels: vec![ControllerChannel {
                type_id: 10,
                selector: 1,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 0,
                key_count: 1,
                parameter: Vec::new(),
            }],
        }]))
    }
    fn retained_animation_controller_flags(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([1, 0]))
    }
}

#[test]
fn callback_active_mode1_to_mode2_rebinds_live_main_row() -> io::Result<()> {
    use crate::complement::{AnimationRequest, ClipFacts, SwitchArm};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&4u32.to_le_bytes());
    for _ in 0..4 {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.loaded_sources[3] = Some(bytes.clone().into());
    actor.animation.precreated_sources[3] = Some(PrecreatedSourceTable::new(bytes.into())?);
    let mut assets = OriginalShape;
    AnimationDriver::prepare_colour_model(&mut world.actors, &mut assets, id)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor
        .anim
        .set_animation(AnimationRequest {
            slot: 3,
            index: 1,
            ..Default::default()
        })
        .map_err(|error| io::Error::other(format!("{error:?}")))?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 20.0,
            ..Default::default()
        },
        1.0,
    )?;
    assert!(actor.anim.running().is_some());
    assert_eq!(
        actor.animation.precreated_sources[3]
            .as_ref()
            .unwrap()
            .mode(),
        1
    );
    actor.animation.colours.as_mut().unwrap().main_targets = None;
    actor.anim.begin_script_step();
    assert!(world.precreate_animation_with_scripts(&mut assets, None, id, 3, 2)?);
    let actor = world.actors.get(id).unwrap();
    assert!(
        actor.anim.running().is_some(),
        "callback StopAnimation is deferred"
    );
    assert_ne!(
        actor.anim.flags() & crate::complement::running_flags::FINISHED,
        0
    );
    let table = actor.animation.precreated_sources[3].as_ref().unwrap();
    assert_eq!(table.mode(), 2);
    assert_eq!(
        table.row_state(1),
        Some(PrecreatedRowState::ComponentsReady)
    );
    assert_eq!(
        actor.animation.colours.as_ref().unwrap().main_targets,
        table.row_plan(1).map(|plan| plan.targets.clone())
    );
    assert!(world.precreate_animation_with_scripts(&mut assets, None, id, 3, 1)?);
    let actor = world.actors.get(id).unwrap();
    assert!(actor.anim.running().is_some());
    let table = actor.animation.precreated_sources[3].as_ref().unwrap();
    assert_eq!(table.mode(), 1);
    assert_eq!(table.row_state(1), Some(PrecreatedRowState::Bare));
    assert!(
        actor
            .animation
            .colours
            .as_ref()
            .unwrap()
            .main_entries
            .is_none()
    );
    assert!(actor.animation.modifiers.bindings(false).is_empty());
    assert!(actor.animation.texture_modifiers.bindings(false).is_empty());
    assert!(actor.animation.collision_fields.bindings(false).is_empty());
    let error = world
        .precreate_animation_with_scripts(&mut assets, None, id, 3, 0)
        .unwrap_err();
    assert!(error.to_string().contains("callback-active Main row"));
    assert!(world.actors.get(id).unwrap().animation.precreated_sources[3].is_some());
    world.actors.get_mut(id).unwrap().modelling_selector = Some(1);
    let command = crate::commands::DecodedCommand {
        offset: 12,
        header: 0,
        opcode: 0x20,
        argument: 1,
        operand_count: 3,
        keep_going: false,
        operands: vec![1141, 1, 2],
    };
    let error = world
        .actor_semantics_command_with_values(
            &mut assets,
            crate::commands::request::RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 1,
            },
            &command,
            None,
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("callback-active Command20"),
        "{error}"
    );
    assert_eq!(world.actors.get(id).unwrap().modelling_selector, Some(1));
    Ok(())
}

struct FailedShape;
impl EventAssets for FailedShape {
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<ColourModelLayout>>> {
        let names = [
            (b"Same".as_slice(), 390),
            (b"Fail".as_slice(), 387),
            (b"Same".as_slice(), 390),
        ];
        let nodes = names
            .into_iter()
            .enumerate()
            .map(|(index, (text, hash))| {
                let mut name = [0; 16];
                name[..text.len()].copy_from_slice(text);
                let object = ColourObjectId {
                    tree_offset: 0,
                    node: index,
                };
                ColourModelNode {
                    source_node_type: 1,
                    source_group_shadow_volume: false,
                    render_flags: 0,
                    name,
                    name_hash: hash,
                    object,
                    destination: ColourDestination::Mesh(object),
                }
            })
            .collect();
        Ok(Some(Arc::new(ColourModelLayout { nodes })))
    }
    fn retained_animation_binding_tracks(
        &mut self,
        address: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        let (text, hash, type_id) = match address.index {
            1 => (b"Fail".as_slice(), 387, 84),
            _ => (b"Same".as_slice(), 390, 10),
        };
        let mut name = [0; 16];
        name[..text.len()].copy_from_slice(text);
        let mut channels = vec![ControllerChannel {
            type_id,
            selector: 1,
            axis: 0,
            per_object_flag: 0,
            parameter_kind: 0,
            key_count: 1,
            parameter: Vec::new(),
        }];
        if address.index == 1 {
            // Native aborts before this modifier, so absent IDOM metadata
            // cannot turn a failed row into a hosted qualification error.
            channels.push(ControllerChannel {
                type_id: 62,
                selector: 1,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 2,
                key_count: 1,
                parameter: 9u32.to_le_bytes().to_vec(),
            });
        }
        Ok(Some(vec![ColourControllerTrack {
            name,
            name_hash: hash,
            lookup_name: true,
            channels,
        }]))
    }
    fn retained_animation_controller_flags(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([1, 0]))
    }
}

struct SkippedModifierShape;
impl EventAssets for SkippedModifierShape {
    fn actor_colour_layout(
        &mut self,
        disk: lycoris_core::DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<ColourModelLayout>>> {
        OriginalShape.actor_colour_layout(disk, selector)
    }
    fn retained_animation_binding_tracks(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        let mut tracks = OriginalShape
            .retained_animation_binding_tracks(address, source)?
            .unwrap();
        let mut missing = [0; 16];
        missing[..7].copy_from_slice(b"Missing");
        tracks.push(ColourControllerTrack {
            name: missing,
            name_hash: 733,
            lookup_name: true,
            channels: vec![ControllerChannel {
                type_id: 62,
                selector: 1,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 2,
                key_count: 1,
                parameter: 9u32.to_le_bytes().to_vec(),
            }],
        });
        Ok(Some(tracks))
    }
    fn retained_animation_controller_flags(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        OriginalShape.retained_animation_controller_flags(address, source)
    }
}

#[test]
fn mode2_missing_named_modifier_track_skips_without_idom_metadata() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&4u32.to_le_bytes());
    for _ in 0..4 {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.loaded_sources[3] = Some(bytes.into());
    assert!(world.construct_precreated_mode2(&mut SkippedModifierShape, id, 3)?);
    let actor = world.actors.get(id).unwrap();
    let table = actor.animation.precreated_sources[3].as_ref().unwrap();
    for row in 0..2 {
        assert_eq!(
            table.row_state(row),
            Some(PrecreatedRowState::ComponentsReady)
        );
        let plan = table.row_plan(row).unwrap();
        assert_eq!(plan.targets, vec![Some(0), None]);
        assert_eq!(
            plan.entries[1].interface,
            crate::animation_colour::ControllerInterface::Absent
        );
        assert_eq!(plan.final_cursor, 0);
    }
    assert_eq!(actor.animation.colours.as_ref().unwrap().name_cursor, 0);
    Ok(())
}

struct ReachedModifierShape {
    known_empty: bool,
    fail_after: bool,
}
impl EventAssets for ReachedModifierShape {
    fn actor_colour_layout(
        &mut self,
        disk: lycoris_core::DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<ColourModelLayout>>> {
        OriginalShape.actor_colour_layout(disk, selector)
    }
    fn actor_precreated_modifier_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<ModifierModelLayout>>> {
        Ok(self
            .known_empty
            .then(|| Arc::new(ModifierModelLayout::default())))
    }
    fn retained_animation_binding_tracks(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        let mut name = [0; 16];
        name[..4].copy_from_slice(b"Same");
        let mut channels = vec![ControllerChannel {
            type_id: 62,
            selector: 1,
            axis: 0,
            per_object_flag: 0,
            parameter_kind: 2,
            key_count: 1,
            parameter: 9u32.to_le_bytes().to_vec(),
        }];
        if self.fail_after {
            channels.push(ControllerChannel {
                type_id: 84,
                selector: 1,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 0,
                key_count: 1,
                parameter: Vec::new(),
            });
        }
        Ok(Some(vec![ColourControllerTrack {
            name,
            name_hash: 390,
            lookup_name: true,
            channels,
        }]))
    }
    fn retained_animation_controller_flags(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([1, 0]))
    }
}

#[test]
fn mode2_reached_modifier_requires_metadata_but_known_empty_owner_is_null() -> io::Result<()> {
    let make_world = || -> io::Result<(World, ActorId)> {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let file = crate::placement::character_file(1141, GameBuild::Usa);
        let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
            unreachable!()
        };
        let mut bytes = b"Kods".to_vec();
        bytes.extend_from_slice(&2u32.to_le_bytes());
        for _ in 0..2 {
            bytes.extend_from_slice(&0u32.to_le_bytes());
        }
        bytes.extend_from_slice(b"FAS\0");
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.set_animation_slot(3, 1025);
        actor.animation.loaded_sources[3] = Some(bytes.into());
        Ok((world, id))
    };
    let (mut missing, id) = make_world()?;
    let error = missing
        .construct_precreated_mode2(
            &mut ReachedModifierShape {
                known_empty: false,
                fail_after: false,
            },
            id,
            3,
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("lacks selected-model IDOM metadata")
    );
    assert!(missing.actors.get(id).unwrap().animation.precreated_sources[3].is_none());
    let (mut empty, id) = make_world()?;
    assert!(empty.construct_precreated_mode2(
        &mut ReachedModifierShape {
            known_empty: true,
            fail_after: false
        },
        id,
        3
    )?);
    let table = empty.actors.get(id).unwrap().animation.precreated_sources[3]
        .as_ref()
        .unwrap();
    assert_eq!(
        table.row_state(0),
        Some(PrecreatedRowState::ComponentsReady)
    );
    assert_eq!(
        table.row_plan(0).unwrap().entries[0].interface,
        crate::animation_colour::ControllerInterface::Present
    );
    Ok(())
}

#[test]
fn mode2_reached_modifier_before_type84_still_requires_metadata() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&2u32.to_le_bytes());
    for _ in 0..2 {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.loaded_sources[3] = Some(bytes.into());
    let error = world
        .construct_precreated_mode2(
            &mut ReachedModifierShape {
                known_empty: false,
                fail_after: true,
            },
            id,
            3,
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("lacks selected-model IDOM metadata")
    );
    assert!(world.actors.get(id).unwrap().animation.precreated_sources[3].is_none());
    Ok(())
}

#[test]
fn mode2_failed_type84_row_preserves_cursor_for_later_duplicate_name() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&6u32.to_le_bytes());
    for _ in 0..6 {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.loaded_sources[3] = Some(bytes.into());
    assert!(world.construct_precreated_mode2(&mut FailedShape, id, 3)?);
    let table = world.actors.get(id).unwrap().animation.precreated_sources[3]
        .as_ref()
        .unwrap();
    assert_eq!(
        table.row_state(0),
        Some(PrecreatedRowState::ComponentsReady)
    );
    assert_eq!(table.row_state(1), Some(PrecreatedRowState::Missing));
    assert_eq!(
        table.row_state(2),
        Some(PrecreatedRowState::ComponentsReady)
    );
    assert_eq!(table.row_plan(2).unwrap().targets, vec![Some(2)]);
    assert_eq!(table.row_plan(2).unwrap().final_cursor, 2);
    Ok(())
}

#[test]
fn eager_mode2_allocates_distinct_alias_rows_and_restores() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&4u32.to_le_bytes());
    for offset in [0u32, u32::MAX, 0, u32::MAX] {
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let source: Arc<[u8]> = bytes.into();
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.loaded_sources[3] = Some(source.clone());
    assert!(world.construct_precreated_mode2(&mut OriginalShape, id, 3)?);
    let actor = world.actors.get(id).unwrap();
    let table = actor.animation.precreated_sources[3].as_ref().unwrap();
    assert_eq!(table.mode(), 2);
    assert_eq!(
        table.row_state(0),
        Some(PrecreatedRowState::ComponentsReady)
    );
    assert_eq!(
        table.row_state(1),
        Some(PrecreatedRowState::ComponentsReady)
    );
    assert_eq!(table.row_plan(0).unwrap().targets, &[Some(0)]);
    assert_eq!(table.row_plan(1).unwrap().targets, &[Some(0)]);
    assert_eq!(table.row_flags(0), Some([1, 0]));
    assert!(Arc::ptr_eq(table.source(), &source));
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("mode2".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .precreated_sources[3]
        .as_mut()
        .unwrap()
        .downgrade_to_mode1()?;
    assert_ne!(world.seeded_digest("mode2".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("mode2".into()), digest);
    Ok(())
}
