use lycoris_core::DiskIndex;
use lycoris_engine::{
    animation_driver::{ActorPose, ClipAddress, PoseRequest, PoseSnapshot},
    world::EventAssets,
};
use lycoris_formats::{fas, kods::Kods};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_complement_samples_real_controller_entries() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let address = ClipAddress {
        disk: DiskIndex(1207),
        set: 1025,
        index: 1,
        slot: 0,
    };
    let source = assets
        .animation_set_source(address.disk, address.set)?
        .ok_or_else(|| io::Error::other("original animation set absent"))?;
    let offset = Kods::parse(&source, 0)?
        .internal_address(address.member() as usize)?
        .ok_or_else(|| io::Error::other("original FAS member absent"))?;
    let animation = fas::parse(&source[offset..], 65_536, fas::Limits::default())?
        .ok_or_else(|| io::Error::other("original FAS absent"))?;
    let eligible = animation
        .tracks
        .iter()
        .flat_map(|track| &track.channels)
        .filter(|channel| {
            lycoris_assets::complement::stamps_complement(channel.type_id)
                && matches!(channel.type_id, 0..=15 | 336)
        })
        .count();
    assert!(
        eligible > 0,
        "source must exercise a transform complement arm"
    );
    println!(
        "USA1207#1.1 complement candidates={eligible}; object={}; modifier={}",
        animation
            .tracks
            .iter()
            .flat_map(|track| &track.channels)
            .filter(|channel| matches!(channel.type_id, 16..=24 | 45..=47))
            .count(),
        animation
            .tracks
            .iter()
            .flat_map(|track| &track.channels)
            .filter(|channel| matches!(channel.type_id, 62..=78))
            .count()
    );

    let mut snapshot = PoseSnapshot::default();
    snapshot.prepare(animation.tracks.len())?;
    let mut pose = ActorPose::default();
    let result = assets
        .sample_pose(
            PoseRequest {
                clip: address,
                model_selector: None,
                frame: -2.0,
                blend: 4.0,
                snapshot: Some(&snapshot),
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("source pose absent"))?;
    assert!(
        result.blended > 0,
        "real source complement entries must evaluate"
    );
    assert_eq!(
        pose.modifier_writes().len(),
        8,
        "real modifier entries retain their source order"
    );
    println!(
        "source sample blended={} cuts={} refusals={} modifier_writes={} object_writes={}",
        result.blended,
        result.cuts,
        result.refusals,
        pose.modifier_writes().len(),
        pose.object_writes().len()
    );
    let mut direct_snapshot =
        lycoris_assets::complement::Snapshot::prepare(animation.tracks.len())?;
    for node in 0..animation.tracks.len() {
        direct_snapshot.seed(
            node,
            lycoris_assets::complement::ComplementPoint {
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
            },
        );
    }
    direct_snapshot.prepare_channel_stamps(&animation)?;
    let binding = lycoris_assets::complement::Binding::identity(animation.tracks.len())?;
    let mut direct_pose = lycoris_assets::animation::Pose::prepare(&animation)?;
    let mut scratch = lycoris_assets::animation::Scratch::new();
    let mut report = lycoris_assets::complement::ComplementReport::prepare(&animation)?;
    lycoris_assets::complement::sample_complement_into(
        &animation,
        -2.0,
        4.0,
        &direct_snapshot,
        &binding,
        lycoris_assets::complement::UnknownPolicy::Cut,
        false,
        &mut direct_pose,
        &mut scratch,
        &mut report,
    )?;
    assert_eq!(
        (report.blended(), report.cuts().len()),
        (result.blended, result.cuts)
    );
    assert_eq!(
        report.cuts().len(),
        8,
        "special 249/252 first-key arm must blend"
    );
    assert!(report.cuts().iter().enumerate().all(|(index, cut)| (
        cut.track,
        cut.channel,
        cut.type_id,
        cut.reason
    ) == (
        17,
        index + 2,
        62,
        lycoris_assets::animation::Refusal::ComplementFloatStamp
    )));
    for cut in report.cuts() {
        println!(
            "cut track={} channel={} type={} reason={:?}",
            cut.track, cut.channel, cut.type_id, cut.reason
        );
    }
    assert!(pose.len() > 0);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_selected_model_texture_modifier_layout() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let mut models = 0;
    for (disk, selector) in [
        (DiskIndex(1207), None),
        (DiskIndex(1207), Some(1)),
        (DiskIndex(1652), Some(1)),
        (DiskIndex(1486), Some(1)),
        (DiskIndex(2410), Some(1)),
        (DiskIndex(2127), Some(1)),
    ] {
        let Some(layout) = assets.actor_texture_modifier_layout(disk, selector)? else {
            continue;
        };
        models += 1;
        let mut counts = [0usize; 4];
        for owner in &layout.owners {
            let kind = match owner.value {
                lycoris_engine::animation_texture_modifier::TextureModifierValue::Scroll {
                    ..
                } => 0,
                lycoris_engine::animation_texture_modifier::TextureModifierValue::Order {
                    ..
                } => 1,
                lycoris_engine::animation_texture_modifier::TextureModifierValue::Palette {
                    ..
                } => 2,
                lycoris_engine::animation_texture_modifier::TextureModifierValue::UvShift {
                    ..
                } => 3,
            };
            counts[kind] += 1;
        }
        println!(
            "selected USA model {} {selector:?}: scroll={} order={} palette={} uv={} unresolved_names={}",
            disk.0,
            counts[0],
            counts[1],
            counts[2],
            counts[3],
            layout.unresolved_names.len()
        );
    }
    assert!(models >= 4);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source and scans character model range"]
fn original_usa_texture_modifier_owner_census() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let mut models = 0usize;
    let mut owners = [0usize; 4];
    let mut unresolved = 0usize;
    let mut duplicate_keys = 0usize;
    let mut failures = Vec::new();
    let mut scroll_modes = [0usize; 256];
    let mut camera_scrolls = Vec::new();
    for disk in 1000..=2600u32 {
        let layout = match assets.actor_texture_modifier_layout(DiskIndex(disk), None) {
            Ok(Some(layout)) => layout,
            Ok(None) => continue,
            Err(error) => {
                failures.push((disk, error.to_string()));
                continue;
            }
        };
        let package = assets
            .selected_model_chain_for_probe(DiskIndex(disk), None)?
            .ok_or_else(|| io::Error::other("selected model chain absent after layout"))?;
        let segments = lycoris_formats::chain::segments(package, 65_536)?;
        for owner in layout.owners.iter().filter(|owner| {
            matches!(
                owner.value,
                lycoris_engine::animation_texture_modifier::TextureModifierValue::Scroll { .. }
            )
        }) {
            let segment = segments
                .iter()
                .find(|segment| segment.offset == owner.segment_offset)
                .ok_or_else(|| io::Error::other("scroll owner segment absent"))?;
            let record = lycoris_formats::texture_order::scroll_records(segment, 65_536)?
                .into_iter()
                .find(|record| record.offset == owner.record_offset)
                .ok_or_else(|| io::Error::other("scroll owner record absent"))?;
            assert_eq!(owner.scroll_record, Some(record));
            scroll_modes[usize::from(record.mode)] += 1;
            if record.mode == 2 {
                camera_scrolls.push((
                    disk,
                    owner.mesh.node,
                    owner.segment_offset,
                    owner.record_offset,
                ));
            }
        }
        models += 1;
        unresolved += layout.unresolved_names.len();
        for (i, owner) in layout.owners.iter().enumerate() {
            let kind = match owner.value {
                lycoris_engine::animation_texture_modifier::TextureModifierValue::Scroll {
                    ..
                } => 0,
                lycoris_engine::animation_texture_modifier::TextureModifierValue::Order {
                    ..
                } => 1,
                lycoris_engine::animation_texture_modifier::TextureModifierValue::Palette {
                    ..
                } => 2,
                lycoris_engine::animation_texture_modifier::TextureModifierValue::UvShift {
                    ..
                } => 3,
            };
            owners[kind] += 1;
            duplicate_keys += usize::from(layout.owners[..i].iter().any(|prior| {
                prior.mesh == owner.mesh
                    && prior.name == owner.name
                    && std::mem::discriminant(&prior.value) == std::mem::discriminant(&owner.value)
            }));
        }
    }
    println!(
        "USA model range 1000..2600: models={models}, scroll={}, order={}, palette={}, uv={}, unresolved_names={unresolved}, duplicate_kind_name_keys={duplicate_keys}",
        owners[0], owners[1], owners[2], owners[3]
    );
    let used_modes: Vec<_> = scroll_modes
        .iter()
        .enumerate()
        .filter(|(_, count)| **count != 0)
        .map(|(mode, count)| (mode, *count))
        .collect();
    println!("selected-model scroll modes={used_modes:?}; camera examples={camera_scrolls:?}");
    assert_eq!(scroll_modes.iter().sum::<usize>(), owners[0]);
    println!("decode failures={failures:?}");
    assert_eq!(models, 1190);
    assert_eq!(owners, [69, 115, 5504, 183]);
    assert_eq!(scroll_modes[0], 52);
    assert_eq!(scroll_modes[2], 17);
    assert_eq!(unresolved, 0);
    assert!(failures.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_camera_scroll_owner_updates_exact_record() -> io::Result<()> {
    use lycoris_engine::animation_texture_modifier::{
        TextureModifierRuntimeState, TextureModifierValue,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let layout = assets
        .actor_texture_modifier_layout(DiskIndex(1827), None)?
        .ok_or_else(|| io::Error::other("USA 1827 selected model absent"))?;
    let owner = *layout
        .owners
        .iter()
        .find(|owner| owner.scroll_record.is_some_and(|record| record.mode == 2))
        .ok_or_else(|| io::Error::other("USA 1827 mode2 scroll owner absent"))?;
    let record = owner.scroll_record.unwrap();
    let mut state = TextureModifierRuntimeState::from_layout((*layout).clone())?;
    let checkpoint = state.clone();
    let axis = [0.0, 1.0, 0.0];
    let to_camera = [0.0, 0.0, 1.0];
    let expected =
        lycoris_formats::texture_order::camera_scroll_counters(&record, axis, to_camera)?;
    assert_ne!(expected, [0, 0]);
    assert!(state.apply_camera_scroll(
        owner.mesh,
        owner.segment_offset,
        owner.record_offset,
        axis,
        to_camera
    )?);
    let selected = state
        .texture_values_for_mesh(owner.mesh)
        .find(|value| {
            value.segment_offset == owner.segment_offset
                && value.record_offset == owner.record_offset
        })
        .ok_or_else(|| io::Error::other("selected mode2 owner missing"))?;
    assert_eq!(
        selected.value,
        TextureModifierValue::Scroll { counters: expected }
    );
    assert_eq!(selected.scroll_record, Some(record));
    let previous = checkpoint
        .texture_values_for_mesh(owner.mesh)
        .find(|value| {
            value.segment_offset == owner.segment_offset
                && value.record_offset == owner.record_offset
        })
        .ok_or_else(|| io::Error::other("checkpoint owner missing"))?;
    assert_eq!(
        previous.value,
        TextureModifierValue::Scroll { counters: [0, 0] }
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_wing_scroll_and_order_live_stamps() -> io::Result<()> {
    use lycoris_engine::{
        animation_colour::ModelColourState,
        animation_texture_modifier::{TextureModifierRuntimeState, TextureModifierValue},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let disk = DiskIndex(1367);
    let address = ClipAddress {
        disk,
        set: 6145,
        index: 1,
        slot: 0,
    };
    let source = assets
        .animation_set_source(disk, address.set)?
        .ok_or_else(|| io::Error::other("USA wing animation set absent"))?;
    let tracks = assets
        .retained_animation_binding_tracks(address, source)?
        .ok_or_else(|| io::Error::other("USA wing binding tracks absent"))?;
    let layout = assets
        .actor_colour_layout(disk, Some(1))?
        .ok_or_else(|| io::Error::other("USA wing selected model absent"))?;
    let textures = assets
        .actor_texture_modifier_layout(disk, Some(1))?
        .ok_or_else(|| io::Error::other("USA wing texture layout absent"))?;
    let mut model = ModelColourState::new(layout)?;
    model.bind_tracks(&tracks, false);
    let mut live = TextureModifierRuntimeState::from_layout((*textures).clone())?;
    live.bind_current(&model, false).map_err(io::Error::other)?;
    let bound: Vec<_> = live
        .bindings(false)
        .iter()
        .filter(|binding| {
            matches!(
                tracks[binding.track].channels[binding.channel].type_id,
                30..=36
            )
        })
        .copied()
        .collect();
    assert_eq!(bound.len(), 5);
    let mut pose = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                clip: address,
                model_selector: Some(1),
                frame: 100.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("USA wing sample absent"))?;
    let saved = live.clone();
    let writes: Vec<_> = pose
        .modifier_writes()
        .iter()
        .filter(|write| matches!(write.type_id, 30..=36))
        .copied()
        .collect();
    assert_eq!(writes.len(), 5);
    for write in writes {
        live.apply_write(write, false).map_err(io::Error::other)?;
    }
    let mut scroll = 0;
    let mut order = 0;
    for binding in &bound {
        let type_id = tracks[binding.track].channels[binding.channel].type_id;
        let stamp = live.stamp(binding, type_id).map_err(io::Error::other)?;
        let owner = live
            .texture_values_for_mesh(binding.owner.mesh)
            .find(|value| {
                value.segment_offset == binding.owner.segment_offset
                    && value.record_offset == binding.owner.record_offset
            })
            .ok_or_else(|| io::Error::other("bound texture record absent"))?;
        match owner.value {
            TextureModifierValue::Scroll { counters } => {
                scroll += 1;
                assert_eq!(stamp, -64.0);
                assert_eq!(stamp, counters[usize::from(binding.axis & 0xf != 0)] as f32);
                assert_eq!(owner.scroll_record.unwrap().mode, 0);
            }
            TextureModifierValue::Order { frame } => {
                order += 1;
                assert_eq!(stamp, 100.0);
                assert_eq!(stamp, frame as f32);
            }
            _ => return Err(io::Error::other("unexpected wing texture owner")),
        }
    }
    assert_eq!((scroll, order), (1, 4));
    let mut before = Vec::new();
    let mut after = Vec::new();
    saved.fold_digest(&mut |word| before.push(word));
    live.fold_digest(&mut |word| after.push(word));
    assert_ne!(before, after, "real SAF writes must change retained owners");
    println!(
        "wing source scroll={scroll} order={order} writes={} changed={}",
        pose.modifier_writes().len(),
        before != after
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_wave_uv_modifier_live_stamps() -> io::Result<()> {
    use lycoris_engine::{
        animation_colour::ModelColourState, animation_texture_modifier::TextureModifierRuntimeState,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let disk = DiskIndex(2410);
    let set = 5 * 1024 + 1;
    let source = assets
        .animation_set_source(disk, set)?
        .ok_or_else(|| io::Error::other("Ridley attack set absent"))?;
    let mut found = None;
    for index in 0..32u32 {
        let address = ClipAddress {
            disk,
            set,
            index,
            slot: 0,
        };
        let Some(tracks) = assets.retained_animation_binding_tracks(address, source.clone())?
        else {
            continue;
        };
        if tracks
            .iter()
            .flat_map(|track| &track.channels)
            .any(|channel| matches!(channel.type_id, 65..=67))
        {
            found = Some((address, tracks));
            break;
        }
    }
    let (address, tracks) = found.ok_or_else(|| io::Error::other("Ridley UV row absent"))?;
    let layout = assets
        .actor_texture_modifier_layout(disk, Some(1))?
        .ok_or_else(|| io::Error::other("Ridley selected model absent"))?;
    let colour_layout = assets
        .actor_colour_layout(disk, Some(1))?
        .ok_or_else(|| io::Error::other("Ridley colour layout absent"))?;
    let mut colour = ModelColourState::new(colour_layout)?;
    colour.bind_tracks(&tracks, false);
    let mut live = TextureModifierRuntimeState::from_layout((*layout).clone())?;
    live.bind_current(&colour, false)
        .map_err(io::Error::other)?;
    let uv_bindings: Vec<_> = live
        .bindings(false)
        .iter()
        .filter(|binding| {
            matches!(
                tracks[binding.track].channels[binding.channel].type_id,
                65..=67
            )
        })
        .copied()
        .collect();
    println!(
        "Ridley UV row={} owners={} bindings={}",
        address.index,
        layout
            .owners
            .iter()
            .filter(|owner| matches!(
                owner.value,
                lycoris_engine::animation_texture_modifier::TextureModifierValue::UvShift { .. }
            ))
            .count(),
        uv_bindings.len()
    );
    assert_eq!(uv_bindings.len(), 8);
    let mut pose = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                clip: address,
                model_selector: Some(1),
                frame: 126.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("Ridley attack sample absent"))?;
    for write in pose
        .modifier_writes()
        .iter()
        .filter(|write| matches!(write.type_id, 65..=67))
    {
        live.apply_write(*write, false).map_err(io::Error::other)?;
    }
    for binding in &uv_bindings {
        let channel = &tracks[binding.track].channels[binding.channel];
        let value = live
            .stamp(binding, channel.type_id)
            .map_err(io::Error::other)?;
        println!(
            "Ridley UV track={} channel={} stamp={value}",
            binding.track, binding.channel
        );
        if channel.axis & 0xf == 0 {
            assert!((value - 0.857_142_8).abs() < 0.000_001);
        } else {
            assert_eq!(value, 0.0);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_world_switch_freezes_morph_complements_and_restores() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        actors::CreateOutcome,
        checkpoint::WorldState,
        complement::{AnimationRequest, behaviour},
        placement::character_file,
        world::{PlaybackPolicy, World},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = character_file(1, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("Jack has no character file"))?;
    let CreateOutcome::Created(id) = world.actors.create(1, 0, Some(file), 0)? else {
        return Err(io::Error::other("Jack actor allocation failed"));
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.modelling_selector = Some(1);
        actor.set_animation_slot(0, 1025);
    }
    let request = AnimationRequest {
        index: 1,
        slot: 0,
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
    println!(
        "initial frame={} clip={:?}",
        world.actors.get(id).unwrap().animation.pose.frame(),
        world.actors.get(id).unwrap().animation.pose.clip()
    );
    assert!(world.animation.park(
        &mut world.actors,
        id,
        AnimationRequest {
            blend: 4.0,
            ..request
        }
    ));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    world.run_actors(&mut assets, 1.0)?;
    let pose = &world.actors.get(id).unwrap().animation.pose;
    println!(
        "switch frame={} blend={} blended={} cuts={} refusals={} unbound={}",
        pose.frame(),
        pose.blend(),
        pose.blended_channels(),
        pose.cut_channels(),
        pose.refusals(),
        pose.unbound_channels()
    );
    assert!(pose.clip().is_some(), "replacement did not run");
    assert_eq!(
        (
            pose.blended_channels(),
            pose.unbound_channels(),
            pose.cut_channels(),
            pose.refusals()
        ),
        (150, 70, 0, 0),
        "selected Jack model must blend only its native-bound entries"
    );
    assert_eq!(pose.cut_channels(), 0);
    let stamps = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .complement
        .capture_stamps()
        .ok_or_else(|| io::Error::other("incoming channel stamps absent"))?;
    let morph_stamps = (2..10)
        .filter(|channel| {
            stamps
                .get(17)
                .and_then(|row| row.get(*channel))
                .copied()
                .flatten()
                .is_some()
        })
        .count();
    assert_eq!(
        morph_stamps, 8,
        "all eight original Morph entry values must freeze"
    );
    let saved = WorldState::capture(&world);
    let checkpoint = world.seeded_digest("am10-source-switch".into());
    world.run_actors(&mut assets, 1.0)?;
    println!(
        "after tick frame={} blended={} cuts={}",
        world.actors.get(id).unwrap().animation.pose.frame(),
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .pose
            .blended_channels(),
        world.actors.get(id).unwrap().animation.pose.cut_channels()
    );
    let uninterrupted = world.seeded_digest("am10-source-switch".into());
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("am10-source-switch".into()), checkpoint);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(
        world.seeded_digest("am10-source-switch".into()),
        uninterrupted
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_camera_object_fields_apply_and_freeze_from_source() -> io::Result<()> {
    use lycoris_engine::{
        animation_colour::{ControllerInterface, ModelColourState},
        animation_driver::ObjectFieldLayout,
        dynamics::{IDENTITY, NodeChannels},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let disk = DiskIndex(1223);
    let set = 2049;
    let source = assets
        .animation_set_source(disk, set)?
        .ok_or_else(|| io::Error::other("USA camera FAS set absent"))?;
    let addresses = [57u32, 58].map(|index| ClipAddress {
        disk,
        set,
        index,
        slot: 0,
    });
    let tracks = [
        assets
            .retained_animation_binding_tracks(addresses[0], source.clone())?
            .ok_or_else(|| io::Error::other("outgoing camera tracks absent"))?,
        assets
            .retained_animation_binding_tracks(addresses[1], source)?
            .ok_or_else(|| io::Error::other("incoming camera tracks absent"))?,
    ];
    let layout = assets
        .actor_colour_layout(disk, Some(1))?
        .ok_or_else(|| io::Error::other("USA camera selected model absent"))?;
    let mut model = ModelColourState::new(layout)?;
    let camera_object = model.layout.nodes[57].object;
    let package = assets
        .selected_model_chain_for_probe(disk, Some(1))?
        .ok_or_else(|| io::Error::other("USA camera package absent"))?;
    let segments = lycoris_formats::chain::segments(package, 65_536)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.offset == camera_object.tree_offset)
        .ok_or_else(|| io::Error::other("camera FSS tree absent"))?;
    let tree = lycoris_formats::ssf::parse(tree_segment, 65_536, 65_536)?;
    let camera_node = &tree.nodes[camera_object.node];
    let auxiliary = camera_node
        .referenced_segment(&segments)?
        .ok_or_else(|| io::Error::other("camera auxiliary segment absent"))?;
    println!(
        "camera aux offset={} magic={:?}",
        segments[auxiliary].offset, segments[auxiliary].magic
    );
    assert_ne!(segments[auxiliary].magic, *b"FSS\0");
    let object_layout = ObjectFieldLayout::from_package(package)?;
    let camera_seed = object_layout
        .seeds
        .iter()
        .find(|seed| seed.object == camera_object)
        .ok_or_else(|| io::Error::other("camera constructor fields absent"))?;
    assert_eq!(camera_seed.values.visibility_200, Some(1.0));
    assert!(camera_seed.values.target_roll_214.is_some());
    assert!(camera_seed.values.object_260.is_some());
    let names: Vec<_> = model.layout.nodes.iter().map(|node| node.name).collect();
    let authored = vec![
        NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: IDENTITY,
            runtime_root: false
        };
        names.len()
    ];
    let mut applied = PoseSnapshot::default();
    applied.prepare_nodes(&names, &authored)?;
    applied.seed_object_fields(&object_layout, &model)?;
    assert_eq!(applied.object_fields(57), Some(camera_seed.values));
    model.bind_tracks(&tracks[0], false);
    let mut pose = ActorPose::default();
    assets
        .sample_pose(
            PoseRequest {
                clip: addresses[0],
                model_selector: Some(1),
                frame: 0.0,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: None,
            },
            &mut pose,
        )?
        .ok_or_else(|| io::Error::other("outgoing camera sample absent"))?;
    assert!(
        pose.object_writes()
            .iter()
            .any(|write| (write.track, write.channel) == (54, 1))
    );
    assert!(
        pose.object_writes()
            .iter()
            .any(|write| (write.track, write.channel) == (54, 2))
    );
    applied.apply_object_writes(&pose, &model, false)?;
    let outgoing = applied
        .object_fields(57)
        .ok_or_else(|| io::Error::other("camera node absent"))?;
    assert!(outgoing.target_roll_214.is_some());
    assert!(outgoing.object_260.is_some());
    model.bind_tracks(&tracks[1], false);
    // This bounded class check isolates the two native ordinary-object arms;
    // full World admission of unrelated palette rows is asserted separately.
    for entry in model.main_entries.as_mut().unwrap() {
        let type_id = tracks[1][entry.track].channels[entry.channel].type_id;
        if !matches!(type_id,16..=24|45..=47) {
            entry.interface = ControllerInterface::Absent;
        }
    }
    let targets = model.complement_targets(false).map_err(io::Error::other)?;
    let mut frozen = applied.clone();
    frozen.set_capture_bindings(&model, &targets)?;
    frozen.freeze_object_stamps(&model, &targets)?;
    let stamps = frozen.capture_stamps().unwrap();
    assert_eq!(
        stamps[54][1],
        Some(
            lycoris_engine::animation_driver::CapturedEntryStamp::Scalar(
                outgoing.target_roll_214.unwrap()
            )
        )
    );
    assert_eq!(
        stamps[54][2],
        Some(
            lycoris_engine::animation_driver::CapturedEntryStamp::Scalar(
                outgoing.object_260.unwrap()
            )
        )
    );
    assert_eq!(frozen.clone(), frozen);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_camera_object_fields_complement_restores() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        actors::CreateOutcome,
        checkpoint::WorldState,
        complement::{AnimationRequest, behaviour},
        placement::character_file,
        world::{PlaybackPolicy, World},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = character_file(17, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("camera actor file absent"))?;
    let CreateOutcome::Created(id) = world.actors.create(17, 0, Some(file), 0)? else {
        return Err(io::Error::other("camera actor allocation failed"));
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.modelling_selector = Some(1);
        actor.set_animation_slot(0, 2049);
    }
    let outgoing = AnimationRequest {
        index: 57,
        slot: 0,
        behaviour: behaviour::REPLACE,
        blend: 0.0,
        ..Default::default()
    };
    assert!(world.animation.park(&mut world.actors, id, outgoing));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    world.run_actors(&mut assets, 1.0)?;
    let incoming = AnimationRequest {
        index: 58,
        blend: 4.0,
        ..outgoing
    };
    assert!(world.animation.park(&mut world.actors, id, incoming));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    world.run_actors(&mut assets, 1.0)?;
    let actor = world.actors.get(id).unwrap();
    let pose = &actor.animation.pose;
    let stamps = actor
        .animation
        .complement
        .capture_stamps()
        .ok_or_else(|| io::Error::other("camera capture stamps unavailable"))?;
    let object_stamps = [1usize, 2]
        .iter()
        .filter(|channel| {
            stamps
                .get(54)
                .and_then(|row| row.get(**channel))
                .copied()
                .flatten()
                .is_some()
        })
        .count();
    println!(
        "camera frame={} blended={} cuts={} refusals={} object_stamps={object_stamps}",
        pose.frame(),
        pose.blended_channels(),
        pose.cut_channels(),
        pose.refusals()
    );
    assert_eq!(object_stamps, 2);
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("am10-camera-object".into());
    world.run_actors(&mut assets, 1.0)?;
    let advanced = world.seeded_digest("am10-camera-object".into());
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("am10-camera-object".into()), digest);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.seeded_digest("am10-camera-object".into()), advanced);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_healstone_visibility_complement_restores() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        actors::CreateOutcome,
        checkpoint::WorldState,
        complement::{AnimationRequest, behaviour},
        placement::character_file,
        world::{PlaybackPolicy, World},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = character_file(8, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("healstone actor file absent"))?;
    let CreateOutcome::Created(id) = world.actors.create(8, 0, Some(file), 0)? else {
        return Err(io::Error::other("healstone actor allocation failed"));
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.modelling_selector = Some(1);
        actor.set_animation_slot(0, 1043);
    }
    let outgoing = AnimationRequest {
        index: 1,
        slot: 0,
        behaviour: behaviour::REPLACE,
        blend: 0.0,
        ..Default::default()
    };
    assert!(world.animation.park(&mut world.actors, id, outgoing));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    world.run_actors(&mut assets, 1.0)?;
    let incoming = AnimationRequest {
        index: 2,
        blend: 4.0,
        ..outgoing
    };
    assert!(world.animation.park(&mut world.actors, id, incoming));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    world.run_actors(&mut assets, 1.0)?;
    let actor = world.actors.get(id).unwrap();
    let pose = &actor.animation.pose;
    let stamps = actor
        .animation
        .complement
        .capture_stamps()
        .ok_or_else(|| io::Error::other("healstone capture stamps unavailable"))?;
    let object_stamps = [28usize, 98, 99, 100, 101]
        .iter()
        .filter(|track| {
            stamps
                .get(**track)
                .and_then(|row| row.get(2))
                .copied()
                .flatten()
                .is_some()
        })
        .count();
    println!(
        "healstone frame={} blended={} cuts={} refusals={} object_stamps={object_stamps}",
        pose.frame(),
        pose.blended_channels(),
        pose.cut_channels(),
        pose.refusals()
    );
    assert_eq!(object_stamps, 5);
    assert_eq!(pose.blended_channels(), 247);
    assert_eq!(pose.cut_channels(), 0);
    assert_eq!(pose.refusals(), 0);
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("am10-healstone".into());
    world.run_actors(&mut assets, 1.0)?;
    let advanced = world.seeded_digest("am10-healstone".into());
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("am10-healstone".into()), digest);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.seeded_digest("am10-healstone".into()), advanced);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_type41_dphase_selected_model_binding() -> io::Result<()> {
    use lycoris_engine::animation_colour::ModelColourState;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let address = ClipAddress {
        disk: DiskIndex(1732),
        set: 5121,
        index: 1,
        slot: 0,
    };
    let source = assets
        .animation_set_source(address.disk, address.set)?
        .ok_or_else(|| io::Error::other("dphase animation set absent"))?;
    let tracks = assets
        .retained_animation_binding_tracks(address, source)?
        .ok_or_else(|| io::Error::other("dphase binding tracks absent"))?;
    for selector in [Some(0), Some(1)] {
        let Some(layout) = assets.actor_colour_layout(address.disk, selector)? else {
            continue;
        };
        let mut model = ModelColourState::new(layout)?;
        model.bind_tracks(&tracks, false);
        let bound: Vec<_> = model
            .main_entries
            .as_ref()
            .unwrap()
            .iter()
            .filter(|entry| tracks[entry.track].channels[entry.channel].type_id == 41)
            .collect();
        println!("dphase selector={selector:?} type41 bound={}", bound.len());
        if selector == Some(1) {
            assert_eq!(bound.len(), 3);
            for (axis, entry) in bound.iter().enumerate() {
                let channel = &tracks[entry.track].channels[entry.channel];
                assert_eq!(usize::from(channel.axis & 15), axis);
                assert_eq!(
                    entry.interface,
                    lycoris_engine::animation_colour::ControllerInterface::Present
                );
                assert_eq!(
                    entry.target,
                    lycoris_engine::animation_colour::ControllerTarget::Node(9)
                );
            }
            for frame in [0.0, 1.0, 2.0] {
                let mut pose = ActorPose::default();
                assets
                    .sample_pose(
                        PoseRequest {
                            clip: address,
                            model_selector: selector,
                            frame,
                            blend: 0.0,
                            snapshot: None,
                            include_script_only: false,
                            second_controller: false,
                            root_only_entries: None,
                            link_context: None,
                        },
                        &mut pose,
                    )?
                    .ok_or_else(|| io::Error::other("type41 sample absent"))?;
                let writes: Vec<_> = pose
                    .colour_writes()
                    .iter()
                    .filter(|write| write.track == 1 && (3..=5).contains(&write.channel))
                    .copied()
                    .collect();
                assert_eq!(writes.len(), 3);
                assert_eq!(
                    writes.iter().map(|write| write.lanes).collect::<Vec<_>>(),
                    [1, 2, 4]
                );
                model
                    .apply_writes(&writes, false)
                    .map_err(io::Error::other)?;
                let rgba = model.colour_value_for_node(9).map_err(io::Error::other)?;
                println!("dphase type41 frame={frame} writes={writes:?} renderer+570={rgba:?}");
                for (axis, write) in writes.iter().enumerate() {
                    assert_eq!(rgba[axis], write.value[axis]);
                }
            }
        }
    }
    // Drive the same authored row through the production one-actor World and
    // its normal publication, not just through the isolated colour owner.
    let (session_assets, _, _) = SourceAssets::open(&path)?;
    let mut session = lycoris_engine::actor_session::ActorSession::new(
        lycoris_core::GameBuild::Usa,
        Box::new(session_assets),
    );
    session.install(2044, 0, 1)?;
    session.load_animation_set(3, 5121)?;
    session.switch_direct(
        3,
        1,
        lycoris_engine::complement::behaviour::REPLACE,
        -1,
        0.0,
        0.0,
        1.0,
        0.0,
    )?;
    session.advance(2)?;
    let published = session
        .frame()
        .and_then(|frame| frame.pose)
        .and_then(|pose| pose.object_colours)
        .ok_or_else(|| io::Error::other("type41 source colour publication absent"))?;
    let target = published
        .iter()
        .find(|row| row.object.node == 9)
        .ok_or_else(|| io::Error::other("type41 selected mesh colour absent"))?;
    assert_eq!(
        target.value,
        [0.999_999_94, 0.999_999_94, 0.999_999_94, 1.0]
    );
    println!("dphase published mesh9 renderer+570={:?}", target.value);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_active_wing_material_restores_exact_render_inputs() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        actors::CreateOutcome,
        checkpoint::WorldState,
        complement::{AnimationRequest, behaviour},
        placement::character_file,
        world::{PlaybackPolicy, World},
    };
    use lycoris_formats::datacenter::entity_for_disk;

    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let disk = DiskIndex(1367);
    let entity = entity_for_disk(disk).ok_or_else(|| io::Error::other("wing entity absent"))?;
    let file = character_file(entity, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("wing character file absent"))?;
    assert_eq!(file.disk, disk);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(entity, 0, Some(file), 0)? else {
        return Err(io::Error::other("wing actor allocation failed"));
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.modelling_selector = Some(1);
        actor.set_animation_slot(0, 6145);
    }
    assert!(world.animation.park(
        &mut world.actors,
        id,
        AnimationRequest {
            index: 1,
            slot: 0,
            behaviour: behaviour::REPLACE,
            blend: 0.0,
            ..Default::default()
        }
    ));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .direct_motion_count = 1;
    for _ in 0..101 {
        world.run_actors(&mut assets, 1.0)?;
    }
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.animation.pose.clip().map(|clip| clip.disk),
        Some(disk)
    );
    let changed: Vec<_> = actor
        .animation
        .texture_modifiers
        .layout()
        .owners
        .iter()
        .filter_map(|owner| {
            actor
                .animation
                .texture_modifiers
                .texture_values_for_mesh(owner.mesh)
                .find(|value| {
                    value.segment_offset == owner.segment_offset
                        && value.record_offset == owner.record_offset
                })
                .filter(|value| value.value != value.initial)
        })
        .collect();
    assert!(
        changed.len() >= 3,
        "wing scroll/order inputs must be active"
    );
    let saved_animation = actor.animation.clone();
    let saved_render = actor.render;
    let saved_placement = actor.placement;
    let saved_auto_rate = actor.auto_rate.clone();
    let saved_camera_fade = actor.camera_fade;
    let saved_model = (actor.file, actor.modelling_selector, actor.data_attached);
    let saved_animation_clock = (
        actor.anim.counter(),
        actor.anim.blend(),
        actor.anim.running(),
    );
    let saved_world = WorldState::capture(&world);
    let saved_digest = world.seeded_digest("p12-active-wing-material".into());

    world.run_actors(&mut assets, 1.0)?;
    let next_animation = world.actors.get(id).unwrap().animation.clone();
    let next_digest = world.seeded_digest("p12-active-wing-material".into());
    assert_ne!(next_digest, saved_digest);
    saved_world.restore(&mut world)?;
    let restored = world.actors.get(id).unwrap();
    assert_eq!(restored.animation, saved_animation);
    assert_eq!(restored.render, saved_render);
    assert_eq!(restored.placement, saved_placement);
    assert_eq!(restored.auto_rate, saved_auto_rate);
    assert_eq!(restored.camera_fade, saved_camera_fade);
    assert_eq!(
        (
            restored.file,
            restored.modelling_selector,
            restored.data_attached
        ),
        saved_model
    );
    assert_eq!(
        (
            restored.anim.counter(),
            restored.anim.blend(),
            restored.anim.running()
        ),
        saved_animation_clock
    );
    assert_eq!(
        world.seeded_digest("p12-active-wing-material".into()),
        saved_digest
    );
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.actors.get(id).unwrap().animation, next_animation);
    assert_eq!(
        world.seeded_digest("p12-active-wing-material".into()),
        next_digest
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_type13_applied_rotation_first_blend() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let address = ClipAddress {
        disk: DiskIndex(1450),
        set: 6145,
        index: 1,
        slot: 0,
    };
    let source = assets
        .animation_set_source(address.disk, address.set)?
        .ok_or_else(|| io::Error::other("ring FAS set absent"))?;
    let offset = Kods::parse(&source, 0)?
        .internal_address(address.member() as usize)?
        .ok_or_else(|| io::Error::other("ring FAS row absent"))?;
    let animation = fas::parse(&source[offset..], 65_536, fas::Limits::default())?
        .ok_or_else(|| io::Error::other("ring FAS animation absent"))?;
    let mut keyed = 0usize;
    for (track, row) in animation.tracks.iter().enumerate() {
        for (channel, entry) in row.channels.iter().enumerate() {
            if entry.type_id == 13 {
                println!(
                    "type13 source track={track} channel={channel} keys={} axis={} slot={}",
                    entry.keys.len(),
                    entry.axis,
                    entry.slot
                );
                println!("  key times={:?}", entry.keys.times());
                keyed += 1;
            }
        }
    }
    assert!(keyed > 0);
    let mut applied = lycoris_assets::animation::Pose::prepare(&animation)?;
    let mut key0 = lycoris_assets::animation::Pose::prepare(&animation)?;
    let mut first_blend = lycoris_assets::animation::Pose::prepare(&animation)?;
    let mut scratch = lycoris_assets::animation::Scratch::new();
    lycoris_assets::animation::sample_into(&animation, 10.0, false, &mut applied, &mut scratch)?;
    lycoris_assets::animation::sample_into(&animation, 0.0, false, &mut key0, &mut scratch)?;
    let mut snapshot = lycoris_assets::complement::Snapshot::prepare(animation.tracks.len())?;
    for track in 0..animation.tracks.len() {
        let rotation =
            lycoris_assets::animation::rotation_axis_quaternion(applied.rotation_axis(track))?
                .or_else(|| applied.rotation(track))
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        snapshot.seed(
            track,
            lycoris_assets::complement::ComplementPoint {
                position: applied.position(track).unwrap_or([0.0; 3]),
                rotation,
                scale: applied.scale(track).unwrap_or([1.0; 3]),
            },
        );
    }
    snapshot.prepare_channel_stamps(&animation)?;
    let binding = lycoris_assets::complement::Binding::identity(animation.tracks.len())?;
    let mut report = lycoris_assets::complement::ComplementReport::prepare(&animation)?;
    lycoris_assets::complement::sample_complement_into(
        &animation,
        -4.0,
        4.0,
        &snapshot,
        &binding,
        lycoris_assets::complement::UnknownPolicy::Cut,
        false,
        &mut first_blend,
        &mut scratch,
        &mut report,
    )?;
    assert!(report.blended() > 0);
    assert!(!report.cuts().iter().any(|cut| cut.type_id == 13));
    for track in [4usize, 5] {
        let applied_z = applied.rotation_axis(track)[2].unwrap();
        let key_z = key0.rotation_axis(track)[2].unwrap();
        let blended_z = first_blend.rotation_axis(track)[2].unwrap();
        println!(
            "ring type13 track={track} applied_frame10_z={applied_z} key0_z={key_z} first_blend_z={blended_z}"
        );
        assert!(
            applied_z.abs() > 0.1,
            "outgoing source pose must be nondefault"
        );
        assert!(
            blended_z.abs() > 0.1,
            "first blend must retain outgoing rotation"
        );
        assert!(
            (blended_z - key_z).abs() > 0.1,
            "first blend must differ from incoming key0"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn original_usa_type12_applied_rotation_first_blend() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let address = ClipAddress {
        disk: DiskIndex(2316),
        set: 5121,
        index: 1,
        slot: 0,
    };
    let source = assets
        .animation_set_source(address.disk, address.set)?
        .ok_or_else(|| io::Error::other("RoDummy FAS set absent"))?;
    let offset = Kods::parse(&source, 0)?
        .internal_address(address.member() as usize)?
        .ok_or_else(|| io::Error::other("RoDummy FAS row absent"))?;
    let animation = fas::parse(&source[offset..], 65_536, fas::Limits::default())?
        .ok_or_else(|| io::Error::other("RoDummy FAS animation absent"))?;
    let mut keyed = 0usize;
    for (track, row) in animation.tracks.iter().enumerate() {
        for (channel, entry) in row.channels.iter().enumerate() {
            if entry.type_id == 12 {
                println!(
                    "type12 source track={track} channel={channel} keys={} axis={} slot={}",
                    entry.keys.len(),
                    entry.axis,
                    entry.slot
                );
                println!("  key times={:?}", entry.keys.times());
                keyed += 1;
            }
        }
    }
    assert!(keyed > 0);
    let mut applied = lycoris_assets::animation::Pose::prepare(&animation)?;
    let mut key0 = lycoris_assets::animation::Pose::prepare(&animation)?;
    let mut first_blend = lycoris_assets::animation::Pose::prepare(&animation)?;
    let mut scratch = lycoris_assets::animation::Scratch::new();
    lycoris_assets::animation::sample_into(&animation, 570.0, false, &mut applied, &mut scratch)?;
    lycoris_assets::animation::sample_into(&animation, 0.0, false, &mut key0, &mut scratch)?;
    let mut snapshot = lycoris_assets::complement::Snapshot::prepare(animation.tracks.len())?;
    for track in 0..animation.tracks.len() {
        let rotation =
            lycoris_assets::animation::rotation_axis_quaternion(applied.rotation_axis(track))?
                .or_else(|| applied.rotation(track))
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        snapshot.seed(
            track,
            lycoris_assets::complement::ComplementPoint {
                position: applied.position(track).unwrap_or([0.0; 3]),
                rotation,
                scale: applied.scale(track).unwrap_or([1.0; 3]),
            },
        );
    }
    snapshot.prepare_channel_stamps(&animation)?;
    let binding = lycoris_assets::complement::Binding::identity(animation.tracks.len())?;
    let mut report = lycoris_assets::complement::ComplementReport::prepare(&animation)?;
    lycoris_assets::complement::sample_complement_into(
        &animation,
        -4.0,
        4.0,
        &snapshot,
        &binding,
        lycoris_assets::complement::UnknownPolicy::Cut,
        false,
        &mut first_blend,
        &mut scratch,
        &mut report,
    )?;
    assert!(report.blended() > 0);
    assert!(!report.cuts().iter().any(|cut| cut.type_id == 12));
    for track in [17usize] {
        let applied_z = applied.rotation_axis(track)[2].unwrap();
        let key_z = key0.rotation_axis(track)[2].unwrap();
        let blended_z = first_blend.rotation_axis(track)[2].unwrap();
        println!(
            "P_star02 type12 track={track} applied_frame570_z={applied_z} key0_z={key_z} first_blend_z={blended_z}"
        );
        assert!(
            applied_z.abs() > 0.1,
            "outgoing source pose must be nondefault"
        );
        assert!(
            blended_z.abs() > 0.1,
            "first blend must retain outgoing rotation"
        );
        assert!(
            (blended_z - key_z).abs() > 0.1,
            "first blend must differ from incoming key0"
        );
    }
    Ok(())
}
