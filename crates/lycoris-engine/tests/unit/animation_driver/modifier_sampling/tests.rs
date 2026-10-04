use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::{
        ColourControllerTrack, ColourDestination, ColourModelLayout, ColourModelNode,
        ColourObjectId, ControllerChannel, ModelColourState,
    },
    animation_precreate::{PrecreatedRowState, PrecreatedSourceTable},
    world::{PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::sync::Arc;

struct CachedSource {
    binds: usize,
}
impl EventAssets for CachedSource {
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
    fn retained_clip_facts(
        &mut self,
        _: super::super::ClipAddress,
        _: Arc<[u8]>,
        _: f32,
        _: bool,
    ) -> io::Result<Option<super::super::ResolvedClip>> {
        Ok(Some(super::super::ResolvedClip {
            clip: crate::complement::ClipFacts {
                length: 20.0,
                ..Default::default()
            },
            tracks: 1,
            root_track: None,
            root_rotation_track: None,
            last_key_frame: 20.0,
        }))
    }
    fn retained_animation_binding_tracks(
        &mut self,
        _: super::super::ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        self.binds += 1;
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
        _: super::super::ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([1, 0]))
    }
}

#[test]
fn normal_morph_uses_one_cached_name_cursor_and_installs_live_owner() -> io::Result<()> {
    use crate::animation_colour::{ControllerInterface, ControllerTarget};
    use crate::animation_precreate::modifiers::{
        ModifierModelLayout, ModifierOwner, ModifierValue,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Same");
    let nodes = (0..2)
        .map(|node| {
            let object = ColourObjectId {
                tree_offset: 0,
                node,
            };
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name,
                name_hash: 390,
                object,
                destination: ColourDestination::Mesh(object),
            }
        })
        .collect();
    let mut model = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;
    model.name_cursor = 1;
    let owner = ModifierOwner {
        mesh: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        modifier: ColourObjectId {
            tree_offset: 0,
            node: 2,
        },
        value: ModifierValue::Morph {
            id: 9,
            initial: 0.25f32.to_bits(),
            low: 0.0f32.to_bits(),
            high: 1.0f32.to_bits(),
        },
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(model);
    actor.animation.modifiers = ModifierRuntimeState::from_layout(&ModifierModelLayout {
        owners: vec![owner],
    })?;
    let tracks = [ColourControllerTrack {
        name,
        name_hash: 390,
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
    }];
    AnimationDriver::bind_normal_controller(&mut world.actors, id, &tracks, Some([1, 0]), false)?;
    let actor = world.actors.get(id).unwrap();
    let colours = actor.animation.colours.as_ref().unwrap();
    assert_eq!(colours.name_cursor, 1);
    assert_eq!(colours.main_targets.as_deref(), Some([Some(1)].as_slice()));
    let entries = colours.main_entries.as_ref().unwrap();
    assert_eq!(entries[0].interface, ControllerInterface::Present);
    assert_eq!(entries[0].target, ControllerTarget::Node(1));
    assert_eq!(actor.animation.modifiers.bindings(false).len(), 1);
    assert_eq!(actor.animation.modifiers.bindings(false)[0].owner, owner);
    Ok(())
}

#[test]
fn cached_secondary_replacement_deletes_old_row_but_can_use_distinct_row() -> io::Result<()> {
    use crate::complement::SubAnimationData;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&6u32.to_le_bytes());
    for offset in [u32::MAX, u32::MAX, 0, u32::MAX, 0, u32::MAX] {
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.precreated_sources[3] = Some(PrecreatedSourceTable::new(bytes.into())?);
    let mut assets = CachedSource { binds: 0 };
    let mut driver = AnimationDriver::new(super::super::AnimationLimits::default());
    let data = |index| SubAnimationData {
        slot: 3,
        index,
        ..Default::default()
    };
    assert!(driver.set_sub_animation(&mut world.actors, &mut assets, id, data(1))?);
    assert_eq!(
        world.actors.get(id).unwrap().animation.precreated_sources[3]
            .as_ref()
            .unwrap()
            .row_state(1),
        Some(PrecreatedRowState::ComponentsReady)
    );
    assert!(driver.set_sub_animation(&mut world.actors, &mut assets, id, data(2))?);
    let actor = world.actors.get(id).unwrap();
    let table = actor.animation.precreated_sources[3].as_ref().unwrap();
    assert_eq!(table.row_state(1), Some(PrecreatedRowState::Deleted));
    assert_eq!(
        table.row_state(2),
        Some(PrecreatedRowState::ComponentsReady)
    );
    assert!(actor.animation.sub.running().is_some());
    let error = driver
        .set_sub_animation(&mut world.actors, &mut assets, id, data(1))
        .unwrap_err();
    assert!(error.to_string().contains("AM05"), "{error}");
    assert_eq!(
        world.actors.get(id).unwrap().animation.precreated_sources[3]
            .as_ref()
            .unwrap()
            .row_state(2),
        Some(PrecreatedRowState::Deleted)
    );
    Ok(())
}

#[test]
fn get_saf_mode1_rebuilds_and_cached_mode2_reuses_exact_binding() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&2u32.to_le_bytes());
    for offset in [0u32, u32::MAX] {
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let source: Arc<[u8]> = bytes.into();
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Same");
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let layout = ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: 390,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, 1025);
    actor.animation.colours = Some(ModelColourState::new(Arc::new(layout))?);
    actor.animation.precreated_sources[3] = Some(PrecreatedSourceTable::new(source)?);
    let address = super::super::ClipAddress {
        disk: file.unwrap().disk,
        set: 1025,
        index: 0,
        slot: 3,
    };
    let mut assets = CachedSource { binds: 0 };
    assert_eq!(
        AnimationDriver::acquire_cached_main(&mut world.actors, &mut assets, id, address)?,
        Some(RowAcquisition::Constructed)
    );
    assert!(AnimationDriver::install_cached_main_bindings(
        &mut world.actors.get_mut(id).unwrap().animation,
        address
    )?);
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .main_targets
            .as_deref(),
        Some([Some(0)].as_slice())
    );
    assert_eq!(assets.binds, 1);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .precreated_sources[3]
        .as_mut()
        .unwrap()
        .stop_main(0)?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.precreated_sources[3]
            .as_ref()
            .unwrap()
            .row_state(0),
        Some(PrecreatedRowState::Bare)
    );
    assert_eq!(
        AnimationDriver::acquire_cached_main(&mut world.actors, &mut assets, id, address)?,
        Some(RowAcquisition::Constructed)
    );
    assert_eq!(assets.binds, 2);
    let plan = world.actors.get(id).unwrap().animation.precreated_sources[3]
        .as_ref()
        .unwrap()
        .row_plan(0)
        .unwrap()
        .clone();
    let table = world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .precreated_sources[3]
        .as_mut()
        .unwrap();
    table.prepare_mode2_native(|_, _, _| {
        Ok(Some((
            PreparedNativeModifierRow {
                controller: plan.clone(),
                modifiers: vec![],
            },
            [1, 0],
        )))
    })?;
    assert_eq!(
        AnimationDriver::acquire_cached_main(&mut world.actors, &mut assets, id, address)?,
        Some(RowAcquisition::Reused)
    );
    assert_eq!(
        assets.binds, 2,
        "mode2 reuse performs no new CreateControllers read"
    );
    Ok(())
}
