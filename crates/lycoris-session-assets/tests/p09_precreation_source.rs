use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    actors::CreateOutcome,
    animation_colour::ModelColourState,
    animation_driver::{ClipAddress, ModifierWrite, ModifierWriteValue},
    animation_precreate::{
        PrecreatedSourceTable,
        collision::CollisionControllerLayout,
        modifiers::{
            ModifierEntryStamp, ModifierRuntimeState, ModifierValue, prepare_native_modifier_row,
        },
    },
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    placement::character_file,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_precreation_row_eligibility() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let mut qualified = 0;
    let mut rejected = 0;
    let mut collision_channels = 0;
    for (disk, set, selector) in [
        (DiskIndex(1652), (6 << 10) | 1, Some(1)),
        (DiskIndex(1207), (1 << 10) | 1, None),
        (DiskIndex(1207), (1 << 10) | 1, Some(0)),
        (DiskIndex(1207), (1 << 10) | 1, Some(1)),
        (DiskIndex(1486), (5 << 10) | 5, Some(1)),
    ] {
        let Some(source) = assets.animation_set_source(disk, set)? else {
            continue;
        };
        let table = PrecreatedSourceTable::new(source.clone())?;
        let Some(layout) = assets.actor_colour_layout(disk, selector)? else {
            continue;
        };
        let mut model = ModelColourState::new(layout)?;
        let Some(modifiers) = assets.actor_precreated_modifier_layout(disk, selector)? else {
            continue;
        };
        let texture = assets
            .actor_texture_modifier_layout(disk, selector)?
            .unwrap_or_default();
        let collision = assets
            .actor_precreated_collision_layout(disk, selector)?
            .map_or_else(CollisionControllerLayout::default, |layout| {
                (*layout).clone()
            });
        println!(
            "modifier owners={} texture owners={} collision nodes={}",
            modifiers.owners.len(),
            texture.owners.len(),
            collision.nodes.len()
        );
        println!(
            "set {}#{} selector {selector:?}: {} rows",
            disk.0,
            set,
            table.rows().len()
        );
        for (index, offset) in table.rows().iter().enumerate() {
            if offset.is_none() {
                continue;
            }
            let address = ClipAddress {
                disk,
                set,
                index: index as u32,
                slot: 7,
            };
            let tracks = assets
                .retained_animation_binding_tracks(address, source.clone())?
                .ok_or_else(|| io::Error::other(format!("FAS row {index} absent")))?;
            let flags = assets.retained_animation_controller_flags(address, source.clone())?;
            for channel in tracks
                .iter()
                .flat_map(|track| &track.channels)
                .filter(|channel| {
                    channel.parameter_kind != 2 && (0xf0..=0xf3).contains(&channel.selector)
                })
            {
                collision_channels += 1;
                println!(
                    "collision selector source {}#{} row {index}: type={} selector={}",
                    disk.0, set, channel.type_id, channel.selector
                );
            }
            match prepare_native_modifier_row(
                &model, &tracks, &modifiers, &texture, &collision, false,
            ) {
                Ok(plan) => {
                    qualified += 1;
                    println!(
                        "qualified row {index}: tracks={} entries={} modifiers={} flags={flags:?} cursor={}",
                        plan.controller.tracks.len(),
                        plan.controller.entries.len(),
                        plan.modifiers.len(),
                        plan.controller.final_cursor
                    );
                    if disk == DiskIndex(1207) && selector == Some(1) && index == 1 {
                        let morphs: Vec<_> = plan
                            .modifiers
                            .iter()
                            .filter(|binding| {
                                binding.track == 17
                                    && (2..=9).contains(&binding.channel)
                                    && matches!(binding.owner.value, ModifierValue::Morph { .. })
                            })
                            .collect();
                        assert_eq!(
                            morphs.len(),
                            8,
                            "all eight original Jack Morph channels bind IDOM owners"
                        );
                        let mut live = ModifierRuntimeState::from_layout(&modifiers)?;
                        live.bind(&plan, false)?;
                        let before = live.clone();
                        for binding in morphs {
                            let channel = &tracks[binding.track].channels[binding.channel];
                            let weight = 0.42f32;
                            live.apply_write(
                                ModifierWrite {
                                    track: binding.track,
                                    channel: binding.channel,
                                    type_id: channel.type_id,
                                    value: ModifierWriteValue::Scalar(weight),
                                },
                                false,
                            )
                            .map_err(io::Error::other)?;
                            let ModifierValue::Morph { low, high, .. } = binding.owner.value else {
                                unreachable!()
                            };
                            let high = f32::from_bits(high);
                            let low = f32::from_bits(low);
                            let capped = if weight < high { weight } else { high };
                            let expected = if capped > low { capped } else { low };
                            assert_eq!(
                                live.stamp_for_entry(binding, channel.type_id, channel.axis),
                                Ok(ModifierEntryStamp::Scalar(expected))
                            );
                        }
                        assert_ne!(
                            live, before,
                            "original Morph write must change live object state"
                        );
                        assert_eq!(
                            live.clone(),
                            live,
                            "checkpoint clone preserves live modifier stamp"
                        );
                    }
                    model.name_cursor = plan.controller.final_cursor;
                }
                Err(reason) => {
                    rejected += 1;
                    println!(
                        "unqualified row {index}: {reason}; tracks={} flags={flags:?}",
                        tracks.len()
                    );
                    if index == 1 {
                        for channel in tracks
                            .iter()
                            .flat_map(|track| &track.channels)
                            .filter(|channel| channel.parameter_kind == 2)
                            .take(12)
                        {
                            println!(
                                "  modifier type={} selector={} parameter={:02x?}",
                                channel.type_id, channel.selector, channel.parameter
                            );
                        }
                    }
                }
            }
        }
    }
    println!(
        "qualified={qualified} unqualified={rejected} collision_channels={collision_channels}"
    );
    assert_eq!(
        qualified, 40,
        "all checked original USA rows have qualified constructor entry targets"
    );
    assert_eq!(
        rejected, 0,
        "authored absent Morph owners are native null targets, not failed constructors"
    );

    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_command2b_mode2_builds_and_downgrades_real_row() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    // Character1141 maps to disk1652; kind6/member1 has one real even row.
    let file = character_file(1141, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("character1141 has no file"))?;
    assert_eq!(file.disk, DiskIndex(1652));
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, Some(file), 0)? else {
        return Err(io::Error::other("could not create source actor"));
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.modelling_selector = Some(1);
    let origin = RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 0,
        script: 1,
    };
    let command = |opcode, argument, operands: Vec<u32>| {
        EngineRequest::Actor(ActorCommand {
            origin,
            command: DecodedCommand {
                offset: 12,
                header: 0,
                opcode,
                argument,
                operand_count: operands.len() as u8,
                keep_going: false,
                operands,
            },
        })
    };
    world.execute(
        &mut assets,
        command(0x20, 1, vec![1141, 1 << (7 + 2), 6145]),
    )?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.precreated_mode(7),
        None
    );
    world.execute(&mut assets, command(0x2b, (2 << 6) | 1, vec![1141, 7]))?;
    let animation = &world.actors.get(id).unwrap().animation;
    assert_eq!(animation.precreated_mode(7), Some(2));
    assert_eq!(
        animation.precreated_row_state(7, 1),
        Some(lycoris_engine::animation_precreate::PrecreatedRowState::ComponentsReady)
    );
    let ready = world.seeded_digest("source-mode2".into());
    world.execute(&mut assets, command(0x2b, (1 << 6) | 1, vec![1141, 7]))?;
    let animation = &world.actors.get(id).unwrap().animation;
    assert_eq!(animation.precreated_mode(7), Some(1));
    assert_eq!(
        animation.precreated_row_state(7, 1),
        Some(lycoris_engine::animation_precreate::PrecreatedRowState::Bare)
    );
    assert_ne!(world.seeded_digest("source-mode2".into()), ready);
    world.execute(&mut assets, command(0x2b, (2 << 6) | 1, vec![1141, 7]))?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.precreated_mode(7),
        Some(2)
    );
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .precreated_row_state(7, 1),
        Some(lycoris_engine::animation_precreate::PrecreatedRowState::ComponentsReady)
    );
    world.execute(&mut assets, command(0x2b, (3 << 6) | 1, vec![1141, 7]))?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.precreated_mode(7),
        Some(2),
        "mode3 preserves the existing mode2 table"
    );
    world.execute(&mut assets, command(0x2b, 1, vec![1141, 7]))?;
    let animation = &world.actors.get(id).unwrap().animation;
    assert_eq!(animation.precreated_mode(7), None);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_collision_f3_writes_selected_rta_volume_field() -> io::Result<()> {
    use lycoris_engine::{
        animation_driver::{ActorPose, PoseRequest},
        animation_precreate::collision::{CollisionRuntimeState, CollisionWriteValue},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let disk = DiskIndex(2141);
    let set = 6145;
    let selector = Some(1);
    let source = assets
        .animation_set_source(disk, set)?
        .ok_or_else(|| io::Error::other("original collision FAS source absent"))?;
    let address = ClipAddress {
        disk,
        set,
        index: 2,
        slot: 7,
    };
    let tracks = assets
        .retained_animation_binding_tracks(address, source.clone())?
        .ok_or_else(|| io::Error::other("original collision FAS tracks absent"))?;
    let layout = assets
        .actor_colour_layout(disk, selector)?
        .ok_or_else(|| io::Error::other("original collision model handler absent"))?;
    let mut model = ModelColourState::new(layout)?;
    let modifiers = assets
        .actor_precreated_modifier_layout(disk, selector)?
        .unwrap_or_default();
    let texture = assets
        .actor_texture_modifier_layout(disk, selector)?
        .unwrap_or_default();
    let collision = assets
        .actor_precreated_collision_layout(disk, selector)?
        .ok_or_else(|| io::Error::other("original RTA collision handler absent"))?;
    let plan =
        prepare_native_modifier_row(&model, &tracks, &modifiers, &texture, &collision, false)
            .map_err(io::Error::other)?;
    assert_eq!(tracks[0].name[..10], *b"AtrDummy01");
    assert_eq!(tracks[0].channels[0].type_id, 331);
    assert_eq!(tracks[0].channels[0].selector, 0xf3);
    assert_eq!(
        plan.controller.entries[0].target,
        lycoris_engine::animation_colour::ControllerTarget::Collision {
            node: 1,
            volume: 0,
            field_offset: 28,
        }
    );
    model.main_tracks = Some(plan.controller.tracks);
    model.main_entries = Some(plan.controller.entries);
    model.main_targets = Some(plan.controller.targets);
    model.name_cursor = plan.controller.final_cursor;
    let mut live = CollisionRuntimeState::from_layout((*collision).clone())?;
    live.bind_current(&model, false).map_err(io::Error::other)?;
    assert_eq!(live.bindings(false).len(), 1);
    let mut pose = ActorPose::default();
    pose.prepare(tracks.len())?;
    let sampled = assets.sample_retained_pose(
        PoseRequest {
            clip: address,
            model_selector: selector,
            frame: 2.0,
            blend: 0.0,
            snapshot: None,
            include_script_only: false,
            second_controller: true,
            root_only_entries: None,
            link_context: None,
        },
        source,
        &mut pose,
    )?;
    assert!(sampled.is_some());
    let writes = pose.collision_writes();
    assert_eq!(writes.len(), 1);
    let CollisionWriteValue::Scalar(value) = writes[0].value else {
        return Err(io::Error::other("original type331 was not a scalar write"));
    };
    assert_eq!((writes[0].track, writes[0].channel), (0, 0));
    live.apply_write(writes[0], false)
        .map_err(io::Error::other)?;
    assert_eq!(
        live.volumes()[0][7],
        value.to_bits(),
        "F3 SetValue331 stores the sampled float at RTA volume +28"
    );
    println!(
        "original collision F3 sampled={} authored={} live={}",
        value,
        f32::from_bits(collision.volume_words[0][7]),
        f32::from_bits(live.volumes()[0][7])
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_world_collision_controller_updates_rta_and_replays() -> io::Result<()> {
    use lycoris_engine::{
        checkpoint::WorldState,
        complement::{AnimationRequest, behaviour},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = character_file(4015, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("entity4015 has no character file"))?;
    assert_eq!(file.disk, DiskIndex(2141));
    let CreateOutcome::Created(id) = world.actors.create(4015, 0, Some(file), 0)? else {
        return Err(io::Error::other("entity4015 actor allocation failed"));
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.modelling_selector = Some(1);
        actor.set_animation_slot(7, 6145);
    }
    let request = AnimationRequest {
        index: 2,
        slot: 7,
        behaviour: behaviour::REPLACE,
        blend: 0.0,
        ..Default::default()
    };
    assert!(world.animation.park(&mut world.actors, id, request));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    world.run_actors(&mut assets, 1.0)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.animation.pose.clip(),
        Some(ClipAddress {
            disk: DiskIndex(2141),
            set: 6145,
            index: 2,
            slot: 7,
        })
    );
    assert_eq!(actor.animation.pose.collision_writes().len(), 1);
    let live = &actor.animation.collision_fields;
    assert_eq!(live.bindings(false).len(), 1);
    let lycoris_engine::animation_precreate::collision::CollisionWriteValue::Scalar(value) =
        actor.animation.pose.collision_writes()[0].value
    else {
        return Err(io::Error::other("entity4015 sampled non-scalar RTA value"));
    };
    assert_eq!(live.volumes()[0][7], value.to_bits());
    let saved = WorldState::capture(&world);
    let checkpoint = world.seeded_digest("rta-collision-source".into());
    world.run_actors(&mut assets, 1.0)?;
    let next = world.seeded_digest("rta-collision-source".into());
    saved.restore(&mut world)?;
    assert_eq!(
        world.seeded_digest("rta-collision-source".into()),
        checkpoint
    );
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.seeded_digest("rta-collision-source".into()), next);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_collision_f0_f1_f2_apply_distinct_rta_fields() -> io::Result<()> {
    use lycoris_engine::{
        animation_driver::{ActorPose, PoseRequest},
        animation_precreate::collision::{CollisionRuntimeState, CollisionWriteValue},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let disk = DiskIndex(2146);
    let set = 5121;
    let selector = Some(1);
    let source = assets
        .animation_set_source(disk, set)?
        .ok_or_else(|| io::Error::other("original F0-F2 source absent"))?;
    let address = ClipAddress {
        disk,
        set,
        index: 2,
        slot: 7,
    };
    let tracks = assets
        .retained_animation_binding_tracks(address, source.clone())?
        .ok_or_else(|| io::Error::other("original F0-F2 tracks absent"))?;
    let layout = assets
        .actor_colour_layout(disk, selector)?
        .ok_or_else(|| io::Error::other("original F0-F2 model absent"))?;
    let mut model = ModelColourState::new(layout)?;
    let modifiers = assets
        .actor_precreated_modifier_layout(disk, selector)?
        .unwrap_or_default();
    let texture = assets
        .actor_texture_modifier_layout(disk, selector)?
        .unwrap_or_default();
    let collision = assets
        .actor_precreated_collision_layout(disk, selector)?
        .ok_or_else(|| io::Error::other("original F0-F2 RTA absent"))?;
    let plan =
        prepare_native_modifier_row(&model, &tracks, &modifiers, &texture, &collision, false)
            .map_err(io::Error::other)?;
    let f_entries: Vec<_> = plan
        .controller
        .entries
        .iter()
        .filter(|entry| {
            entry.track == 3 && matches!(tracks[3].channels[entry.channel].selector, 0xf0..=0xf2)
        })
        .collect();
    assert_eq!(f_entries.len(), 3);
    for entry in &f_entries {
        let channel = &tracks[entry.track].channels[entry.channel];
        let expected_offset = match channel.selector {
            0xf0 => 0,
            0xf1 => 4,
            0xf2 => 8,
            _ => unreachable!(),
        };
        assert_eq!(
            entry.target,
            lycoris_engine::animation_colour::ControllerTarget::Collision {
                node: 1,
                volume: 0,
                field_offset: expected_offset,
            }
        );
    }
    model.main_tracks = Some(plan.controller.tracks);
    model.main_entries = Some(plan.controller.entries);
    model.main_targets = Some(plan.controller.targets);
    let mut live = CollisionRuntimeState::from_layout((*collision).clone())?;
    live.bind_current(&model, false).map_err(io::Error::other)?;
    let mut pose = ActorPose::default();
    pose.prepare(tracks.len())?;
    assert!(
        assets
            .sample_retained_pose(
                PoseRequest {
                    clip: address,
                    model_selector: selector,
                    frame: 2.0,
                    blend: 0.0,
                    snapshot: None,
                    include_script_only: false,
                    second_controller: true,
                    root_only_entries: None,
                    link_context: None,
                },
                source,
                &mut pose
            )?
            .is_some()
    );
    let writes: Vec<_> = pose
        .collision_writes()
        .iter()
        .filter(|write| write.track == 3)
        .copied()
        .collect();
    assert_eq!(writes.len(), 3);
    for write in writes {
        let CollisionWriteValue::Scalar(value) = write.value else {
            return Err(io::Error::other(
                "original F0-F2 collision sample is not float",
            ));
        };
        let selector = tracks[write.track].channels[write.channel].selector;
        let word = match selector {
            0xf0 => 0,
            0xf1 => 1,
            0xf2 => 2,
            _ => unreachable!(),
        };
        live.apply_write(write, false).map_err(io::Error::other)?;
        assert_eq!(
            live.volumes()[0][word],
            value.to_bits(),
            "selected RTA word must receive its own controller entry value"
        );
    }
    Ok(())
}
