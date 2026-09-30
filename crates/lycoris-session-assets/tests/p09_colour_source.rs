use lycoris_core::DiskIndex;
use lycoris_engine::{animation_colour::ColourDestination, world::EventAssets};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
#[ignore = "requires original USA game source"]
fn p09_source_model_colour_targets_preserve_node_identity_and_emitter_owner() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let layout = assets
        .actor_colour_layout(DiskIndex(1367), Some(1))?
        .ok_or_else(|| io::Error::other("Quasar model colour layout absent"))?;
    let tree = assets
        .actor_node_tree(DiskIndex(1367), Some(1))?
        .ok_or_else(|| io::Error::other("Quasar model hierarchy absent"))?;
    assert_eq!(layout.nodes.len(), tree.0.len());
    for (node, name) in layout.nodes.iter().zip(&tree.0) {
        assert_eq!(&node.name, name);
    }
    let name = |n: &[u8; 16]| {
        String::from_utf8_lossy(n.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
    };
    for expected in ["P_WR", "P_WL"] {
        let node = layout
            .nodes
            .iter()
            .find(|n| name(&n.name) == expected)
            .ok_or_else(|| io::Error::other(format!("missing emitter {expected}")))?;
        assert_eq!(
            node.destination,
            ColourDestination::ParticleEngine(node.object)
        );
    }
    let meshes: Vec<_> = layout
        .nodes
        .iter()
        .filter_map(|n| match n.destination {
            ColourDestination::Mesh(id) => Some(id),
            _ => None,
        })
        .collect();
    assert!(!meshes.is_empty());
    for (i, a) in meshes.iter().enumerate() {
        assert!(!meshes[i + 1..].contains(a));
    }
    eprintln!(
        "disk1367 model1: {} model nodes, {} distinct mesh colours; both wing emitters qualified",
        layout.nodes.len(),
        meshes.len()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn p09_source_controller_binding_metadata_is_retained_without_sampling() -> io::Result<()> {
    use lycoris_engine::animation_driver::ClipAddress;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    // Previously traced light-elf attach sub-controller, original USA member2.
    let address = ClipAddress {
        disk: DiskIndex(1652),
        set: (6 << 10) | 1,
        index: 1,
        slot: 7,
    };
    let flags = assets
        .animation_controller_flags(address)?
        .ok_or_else(|| io::Error::other("source controller flags absent"))?;
    assert_eq!(assets.animation_controller_flags(address)?, Some(flags));
    assert_eq!(flags, [1, 0]);
    eprintln!("source1652 controller header flags: {flags:?}");
    let tracks = assets
        .animation_binding_tracks(address)?
        .ok_or_else(|| io::Error::other("source1652#6.1/2 has no controller metadata"))?;
    assert!(!tracks.is_empty());
    assert!(tracks.iter().any(|t| t.lookup_name && t.name[0] != 0));
    assert_eq!(
        assets.animation_binding_tracks(address)?,
        Some(tracks.clone())
    );
    let layout = assets
        .actor_colour_layout(DiskIndex(1652), Some(1))?
        .ok_or_else(|| io::Error::other("source1652 model1 layout absent"))?;
    let mut state = lycoris_engine::animation_colour::ModelColourState::new(layout)?;
    state.bind_tracks(&tracks, true);
    assert_eq!(state.sub_tracks.as_ref(), Some(&tracks));
    assert!(tracks.iter().all(|track| !track.channels.is_empty()));
    assert_eq!(
        tracks
            .iter()
            .map(|track| track
                .channels
                .iter()
                .map(|channel| (
                    channel.type_id,
                    channel.selector,
                    channel.axis,
                    channel.key_count
                ))
                .collect::<Vec<_>>())
            .collect::<Vec<_>>(),
        vec![
            vec![(70, 24, 0, 3), (75, 26, 0, 3), (251, 110, 0, 4)],
            vec![(28, 10, 0, 1)],
        ]
    );
    for track in &tracks {
        eprintln!("authored channels: {:?}", track.channels);
    }
    let targets = state.sub_targets.as_ref().unwrap();
    assert!(
        targets.iter().any(Option::is_some),
        "source controller must bind to its actual model"
    );
    for (track, target) in tracks.iter().zip(targets) {
        if let Some(target) = target {
            let node = &state.layout.nodes[*target];
            let nul = |name: &[u8; 16]| name.iter().position(|b| *b == 0).unwrap_or(16);
            assert_eq!(
                &track.name[..nul(&track.name)],
                &node.name[..nul(&node.name)]
            );
        }
    }
    eprintln!("source1652 controller targets: {:?}", targets);

    eprintln!(
        "source1652#6.1/2: {} unsampled controller records, {} name lookups",
        tracks.len(),
        tracks.iter().filter(|t| t.lookup_name).count()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn p09_precreated_set_source_retains_exact_even_member_table() -> io::Result<()> {
    use lycoris_engine::animation_driver::ClipAddress;
    use lycoris_formats::kods::Kods;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let set = (1 << 10) | 1;
    let bytes = assets
        .animation_set_source(DiskIndex(1207), set)?
        .ok_or_else(|| io::Error::other("Jack animation set absent"))?;
    let table = Kods::parse(&bytes, 0)?;
    let controller_count = (table.count + 1) / 2;
    assert_eq!((table.count, controller_count), (250, 125));
    let owned = lycoris_engine::animation_precreate::PrecreatedSourceTable::new(bytes.clone())?;
    assert_eq!(owned.rows().len(), controller_count);
    assert!(std::sync::Arc::ptr_eq(owned.source(), &bytes));
    let mut present = 0;
    for index in 0..controller_count {
        assert_eq!(
            owned.source_offset(index),
            table.internal_address(index * 2)?
        );
        let Some(offset) = owned.source_offset(index) else {
            continue;
        };
        // Precreate stores a source pointer; it does not drop aliases or
        // pre-evaluate keys. Compare raw HFAS flags with the existing consumer.
        assert_eq!(&bytes[offset..offset + 4], b"FAS\0");
        let animation = lycoris_formats::fas::parse(
            &bytes[offset..],
            65536,
            lycoris_formats::fas::Limits::default(),
        )?
        .ok_or_else(|| io::Error::other("HFAS segment absent"))?;
        let header = offset + animation.header_offset;
        let address = ClipAddress {
            disk: DiskIndex(1207),
            set,
            index: index as u32,
            slot: 0,
        };
        assert_eq!(
            assets.animation_controller_flags(address)?,
            Some([bytes[header + 0x10], bytes[header + 0x11]])
        );
        present += 1;
    }
    assert_eq!(present, 14);
    let retained = bytes.clone();
    drop(assets);
    assert!(std::sync::Arc::ptr_eq(&bytes, &retained));
    assert_eq!(Kods::parse(&retained, 0)?.count, table.count);
    println!(
        "USA1207#1.1: {} KODS members, {controller_count} native table entries, {present} nonnull controller sources retained",
        table.count
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn retained_controller_playback_is_independent_of_current_address_cache() -> io::Result<()> {
    use lycoris_engine::animation_driver::{ActorPose, ClipAddress, PoseRequest};
    use lycoris_formats::{fas, kods::Kods};
    use std::sync::Arc;
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| io::Error::other("source required"))?,
    );
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let address = ClipAddress {
        disk: DiskIndex(1207),
        set: 1025,
        index: 1,
        slot: 0,
    };
    let source = assets
        .animation_set_source(address.disk, address.set)?
        .unwrap();
    let normal = assets.clip_facts_at(address, 4.0, false)?.unwrap();
    let retained = assets
        .retained_clip_facts(address, source.clone(), 4.0, false)?
        .unwrap();
    assert_eq!(normal, retained);
    let offset = Kods::parse(&source, 0)?
        .internal_address(address.member() as usize)?
        .unwrap();
    let header = offset
        + fas::parse(&source[offset..], 65536, fas::Limits::default())?
            .unwrap()
            .header_offset;
    // Explicit harness mutation creates a second source incarnation at the
    // SAME logical address. Its duration must not overwrite either cache.
    let mut changed = source.to_vec();
    let duration = normal.clip.length + 17.0;
    changed[header + 12..header + 16].copy_from_slice(&duration.to_le_bytes());
    let changed: Arc<[u8]> = changed.into();
    assert_eq!(
        assets
            .retained_clip_facts(address, changed, 4.0, false)?
            .unwrap()
            .clip
            .length,
        duration
    );
    assert_eq!(assets.clip_facts_at(address, 4.0, false)?.unwrap(), normal);
    assert_eq!(
        assets
            .retained_clip_facts(address, source.clone(), 4.0, false)?
            .unwrap(),
        normal
    );
    let mut direct = ActorPose::default();
    let mut owned = ActorPose::default();
    let request = || PoseRequest {
        clip: address,
        model_selector: None,
        frame: 4.0,
        blend: 0.0,
        snapshot: None,
        include_script_only: false,
        second_controller: false,
        root_only_entries: None,
        link_context: None,
    };
    let a = assets.sample_pose(request(), &mut direct)?.unwrap();
    let b = assets
        .sample_retained_pose(request(), source.clone(), &mut owned)?
        .unwrap();
    assert_eq!(a, b);
    assert_eq!(direct, owned);
    let parsed = assets.parsed_clip_cache_stats().unwrap().clips;
    for _ in 0..3 {
        assets.sample_retained_pose(request(), source.clone(), &mut owned)?;
    }
    assert_eq!(
        assets.parsed_clip_cache_stats().unwrap().clips,
        parsed,
        "repeat sampling must reuse prepared decode"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA game source"]
fn retained_metadata_signal_and_script_do_not_follow_address_replacement() -> io::Result<()> {
    use lycoris_engine::animation_driver::ClipAddress;
    use lycoris_formats::{fas, kods::Kods};
    use std::sync::Arc;
    let path = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| io::Error::other("source required"))?,
    );
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let address = ClipAddress {
        disk: DiskIndex(1652),
        set: (6 << 10) | 1,
        index: 1,
        slot: 7,
    };
    let source = assets
        .animation_set_source(address.disk, address.set)?
        .unwrap();
    let normal_tracks = assets.animation_binding_tracks(address)?.unwrap();
    let normal_flags = assets.animation_controller_flags(address)?.unwrap();
    let normal_script = assets.animation_script(address)?;
    assert_eq!(
        assets.retained_animation_binding_tracks(address, source.clone())?,
        Some(normal_tracks.clone())
    );
    assert_eq!(
        assets.retained_animation_controller_flags(address, source.clone())?,
        Some(normal_flags)
    );
    assert_eq!(
        assets.retained_animation_script(address, source.clone())?,
        normal_script
    );

    let offset = Kods::parse(&source, 0)?
        .internal_address(address.member() as usize)?
        .unwrap();
    let animation = fas::parse(&source[offset..], 65536, fas::Limits::default())?.unwrap();
    let (track, signal) = animation
        .tracks
        .iter()
        .find_map(|track| {
            track
                .channels
                .iter()
                .find(|channel| channel.is_section_marker())
                .map(|channel| (track, channel))
        })
        .expect("source1652 includes an actual scalar signal");
    assert_eq!(
        (signal.type_id, signal.key_count, signal.parameter_kind),
        (28, 1, 0)
    );
    let name = track.name_bytes().to_vec();
    let original = assets.animation_signal(address, &name, 0.0)?.unwrap();
    assert_eq!(
        assets.retained_animation_signal(address, source.clone(), &name, 0.0)?,
        Some(original)
    );
    // Explicit source-incarnation harness edits only: independent header flag,
    // destination name and constant signal key at the same logical address.
    let mut changed = source.to_vec();
    changed[offset + animation.header_offset + 0x10] ^= 1;
    changed[offset + animation.tracks[0].offset] = b'X';
    let key_value = offset + signal.offset + 0x10 + 4;
    changed[key_value..key_value + 4].copy_from_slice(&(original + 7.0).to_le_bytes());
    let changed: Arc<[u8]> = changed.into();
    assert_eq!(
        assets.retained_animation_controller_flags(address, changed.clone())?,
        Some([normal_flags[0] ^ 1, normal_flags[1]])
    );
    let changed_tracks = assets
        .retained_animation_binding_tracks(address, changed.clone())?
        .unwrap();
    assert_eq!(changed_tracks[0].name[0], b'X');
    assert_ne!(changed_tracks, normal_tracks);
    for frame in [0.0, 4.0, 20.0] {
        assert_eq!(
            assets.retained_animation_signal(address, changed.clone(), &name, frame)?,
            Some(original + 7.0)
        );
        assert_eq!(
            assets.retained_animation_signal(address, source.clone(), &name, frame)?,
            Some(original)
        );
        assert_eq!(
            assets.animation_signal(address, &name, frame)?,
            Some(original)
        );
    }
    assert_eq!(
        assets.animation_binding_tracks(address)?,
        Some(normal_tracks.clone())
    );
    assert_eq!(
        assets.retained_animation_binding_tracks(address, source.clone())?,
        Some(normal_tracks)
    );
    assert_eq!(
        assets.animation_controller_flags(address)?,
        Some(normal_flags)
    );
    assert_eq!(assets.animation_script(address)?, normal_script);

    // A tiny declared harness KODS isolates the paired odd member without
    // borrowing the current address's source or manufacturing a live script.
    let script_set = |marker: u8, missing: bool, length: usize| -> Arc<[u8]> {
        let mut bytes = b"Kods".to_vec();
        bytes.extend_from_slice(&4u32.to_le_bytes());
        for entry in [
            u32::MAX,
            u32::MAX,
            u32::MAX,
            if missing { u32::MAX } else { 0 },
        ] {
            bytes.extend_from_slice(&entry.to_le_bytes());
        }
        bytes.extend(std::iter::repeat_n(marker, length));
        bytes.into()
    };
    let a = script_set(17, false, 12);
    let b = script_set(23, false, 12);
    for _ in 0..2 {
        assert_eq!(
            assets
                .retained_animation_script(address, a.clone())?
                .as_deref(),
            Some(&[17u8; 12][..])
        );
        assert_eq!(
            assets
                .retained_animation_script(address, b.clone())?
                .as_deref(),
            Some(&[23u8; 12][..])
        );
    }
    assert!(
        assets
            .retained_animation_script(address, script_set(0, true, 12))?
            .is_none()
    );
    assert!(
        assets
            .retained_animation_script(address, script_set(0, false, 11))?
            .is_none()
    );
    let mut malformed = a.to_vec();
    malformed[20..24].copy_from_slice(&9999u32.to_le_bytes());
    assert!(
        assets
            .retained_animation_script(address, malformed.into())
            .is_err()
    );
    assert_eq!(assets.animation_script(address)?, normal_script);
    Ok(())
}
