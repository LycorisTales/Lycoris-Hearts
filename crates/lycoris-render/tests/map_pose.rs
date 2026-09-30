use lycoris_render::map_pose::{self, MapTrackClock};
use std::io;

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_owned())
}

/// Map 6's slot-3 chain and slot-4 animation, or `None` with a printed reason.
fn map_six() -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(None);
    };
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(None);
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let scene = files.read(&"212/3~0".parse().map_err(|e| other(&format!("{e}")))?)?;
    let animation = files.read(&"212/4~0".parse().map_err(|e| other(&format!("{e}")))?)?;
    Ok(Some((scene, animation)))
}

#[test]
fn the_map_counter_reproduces_the_console_live_map_objects() -> io::Result<()> {
    let Some((scene, animation)) = map_six()? else {
        return Ok(());
    };
    // Reference states use counters 408 and 2032 at world-clock tick 6,678,000 (day frame
    // 34.29516). Raw float bits avoid decimal rounding.
    for (counter, fire, stove) in [
        (
            408.0f32,
            [0xbce8_7bd5u32, 0x3f34_df9e, 0x3ce8_7bd5, 0x3f34_df9c],
            // node 41 `spot_stove01`, `+0x20`
            [0x4449_b9dau32, 0xc443_c28c, 0x4370_5c06],
        ),
        (
            2032.0,
            [0xbc90_4ce5, 0x3f34_f693, 0x3c90_4ce5, 0x3f34_f691],
            [0x444b_4c7c, 0xc443_c28d, 0x4368_e609],
        ),
    ] {
        let fire = fire.map(f32::from_bits);
        let stove = stove.map(f32::from_bits);
        let sampled = map_pose::sample_map_pose(
            &scene,
            Some(animation.as_slice()),
            65536,
            lycoris_formats::fas::Limits::default(),
            34.29516,
            Some(counter - 1.0),
        )?
        .ok_or_else(|| other("map 6 produced no map pose"))?;
        let node = |index: usize| sampled.pose.node(index);
        let rotation = node(37)
            .rotation
            .ok_or_else(|| other("P_fire01 was not posed"))?;
        for (got, want) in rotation.iter().zip(&fire) {
            assert!(
                (got - want).abs() <= 1e-6,
                "counter {counter}: P_fire01 {rotation:?} against the console's {fire:?}"
            );
        }
        let position = node(41)
            .position
            .ok_or_else(|| other("spot_stove01 was not posed"))?;
        for (got, want) in position.iter().zip(&stove) {
            assert!(
                (got - want).abs() <= 1e-3,
                "counter {counter}: spot_stove01 {position:?} against the console's {stove:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn the_day_frame_population_poses_every_channel_of_a_wld_node() -> io::Result<()> {
    let Some((scene, animation)) = map_six()? else {
        return Ok(());
    };
    // Both 500/13 savestates hold day frame 34.29516 and both hold this exact
    // quaternion at node 45, whatever their counters are.
    let console = [0xbf19_5230u32, 0x3ec0_76f2, 0x3ec0_76ef, 0x3f19_5231].map(f32::from_bits);
    for counter in [407.0f32, 2031.0] {
        let sampled = map_pose::sample_map_pose(
            &scene,
            Some(animation.as_slice()),
            65536,
            lycoris_formats::fas::Limits::default(),
            34.29516,
            Some(counter),
        )?
        .ok_or_else(|| other("map 6 produced no map pose"))?;
        let rotation = sampled
            .pose
            .node(45)
            .rotation
            .ok_or_else(|| other("WLD_hari01 was not posed"))?;
        for (got, want) in rotation.iter().zip(&console) {
            assert!(
                (got - want).abs() <= 1e-6,
                "counter {counter}: WLD_hari01 {rotation:?} against the console's {console:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn named_object_end_pose_matches_the_console_door_matrix() -> io::Result<()> {
    let Some((scene, animation)) = map_six()? else {
        return Ok(());
    };
    let mut name = [0; 16];
    name[..10].copy_from_slice(b"EVA_DOOR02");
    let frame = lycoris_engine::world::map_object_animation::Frame {
        node: 86,
        name,
        frame: 60.0,
        written_this_run: false,
    };

    let pose = map_pose::sample_map_pose_with_objects(
        &scene,
        Some(&animation),
        65536,
        Default::default(),
        34.29516,
        Some(2031.0),
        &[frame],
    )?
    .ok_or_else(|| other("door pose missing"))?;
    let matrix = pose
        .matrices
        .get(86)
        .and_then(Option::as_ref)
        .ok_or_else(|| other("door matrix missing"))?
        .world;
    let Some(memory) = super::common::reference_memory("map-006-event-late")? else {
        return Ok(());
    };
    for (lane, value) in matrix.iter().flatten().enumerate() {
        let at = 0x0093d6b0 + 0x90 + lane * 4;
        let bytes = memory
            .get(at..at + 4)
            .ok_or_else(|| other("door EE matrix"))?;
        let console = f32::from_le_bytes(bytes.try_into().map_err(io::Error::other)?);
        assert!(
            (value - console).abs() < 1e-4,
            "lane{lane}: {value} vs{console}"
        );
    }
    println!("door held END60 world={matrix:?}");
    Ok(())
}

#[test]
fn the_750_gate_holds_section_2_and_matches_the_console_open_pose() -> io::Result<()> {
    let Some((scene, animation)) = map_package(754)? else {
        return Ok(());
    };
    let Some(memory) = super::common::reference_memory("map-754-gate")? else {
        return Ok(());
    };
    let mut name = [0; 16];
    name[..10].copy_from_slice(b"EVA_gaimon");
    let frame = lycoris_engine::world::map_object_animation::Frame {
        node: 55,
        name,
        frame: 450.0,
        written_this_run: false,
    };

    let pose = map_pose::sample_map_pose_with_objects(
        &scene,
        Some(&animation),
        65536,
        Default::default(),
        crate_day_frame(19),
        Some(212.0),
        &[frame],
    )?
    .ok_or_else(|| other("map 548 produced no map pose"))?;
    let local = pose.pose.node(55);
    let position = local
        .position
        .ok_or_else(|| other("EVA_gaimon was not posed"))?;

    let console = [0x4555_F3C4u32, 0xC42D_81BC, 0x4245_28D0].map(f32::from_bits);
    for (got, want) in position.iter().zip(&console) {
        assert!(
            (got - want).abs() <= 1e-2,
            "EVA_gaimon at section 2 {position:?} against the console's {console:?}"
        );
    }

    let closed = map_pose::sample_map_pose_with_objects(
        &scene,
        Some(&animation),
        65536,
        Default::default(),
        crate_day_frame(19),
        Some(212.0),
        &[],
    )?
    .ok_or_else(|| other("map 548 produced no map pose"))?;
    assert!(
        closed.pose.node(55).position.is_none(),
        "SettingMap halts EVA_gaimon, so only the named play may pose it"
    );
    // The console's `+0x90` for the same object, built from the same local.
    let matrix = pose
        .matrices
        .get(55)
        .and_then(Option::as_ref)
        .ok_or_else(|| other("EVA_gaimon matrix missing"))?
        .world;
    for (lane, value) in matrix.iter().flatten().enumerate() {
        let at = 0x009d_89f0 + 0x90 + lane * 4;
        let bytes = memory
            .get(at..at + 4)
            .ok_or_else(|| other("EVA_gaimon EE matrix"))?;
        let live = f32::from_le_bytes(bytes.try_into().map_err(io::Error::other)?);
        assert!(
            (value - live).abs() < 1e-3,
            "lane{lane}: {value} vs the console's {live}"
        );
    }
    println!("EVA_gaimon section2 local={position:?} world={matrix:?}");
    Ok(())
}

/// `day_frame` for a whole hour of the world clock, the value
/// `WorldClock::day_frame` publishes.
fn crate_day_frame(hour: u32) -> f64 {
    f64::from(hour) * 1440.0 / 24.0
}

/// One map archive's slot-3 chain and slot-4 animation by **disk file**
/// number (`GetMapFileNumber`: map id + 206), or `None` with a printed reason.
fn map_package(disk: u32) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(None);
    };
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(None);
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let scene = files.read(
        &format!("{disk}/3~0")
            .parse()
            .map_err(|e| other(&format!("{e}")))?,
    )?;
    let animation = files.read(
        &format!("{disk}/4~0")
            .parse()
            .map_err(|e| other(&format!("{e}")))?,
    )?;
    Ok(Some((scene, animation)))
}

#[test]
fn settingmap_halts_the_eva_camera_and_ambient_tracks_of_map_six() -> io::Result<()> {
    let Some((scene, animation)) = map_six()? else {
        return Ok(());
    };
    let sampled = map_pose::sample_map_pose(
        &scene,
        Some(animation.as_slice()),
        65536,
        lycoris_formats::fas::Limits::default(),
        34.29516,
        Some(407.0),
    )?
    .ok_or_else(|| other("map 6 produced no map pose"))?;
    let halted: Vec<&str> = sampled
        .rows
        .iter()
        .filter(|row| row.clock == MapTrackClock::Halted)
        .map(|row| row.name.as_str())
        .collect();
    assert!(halted.contains(&"AmbientColor"), "{halted:?}");
    assert!(halted.contains(&"RailCam01"), "{halted:?}");
    assert!(halted.contains(&"EVA_DOOR02"), "{halted:?}");

    assert_eq!(sampled.pose.node(86).rotation, None);
    assert_eq!(sampled.pose.node(1).position, None, "AnimCam01");
    // And the two the counter does drive are posed.
    assert_eq!(
        sampled
            .rows
            .iter()
            .find(|row| row.name == "P_fire01")
            .map(|row| row.clock),
        Some(MapTrackClock::MapAnimation)
    );
    assert!(sampled.pose.node(37).rotation.is_some());
    Ok(())
}

#[test]
fn without_a_counter_only_the_day_frame_population_is_posed() -> io::Result<()> {
    let Some((scene, animation)) = map_six()? else {
        return Ok(());
    };
    let sampled = map_pose::sample_map_pose(
        &scene,
        Some(animation.as_slice()),
        65536,
        lycoris_formats::fas::Limits::default(),
        34.29516,
        None,
    )?
    .ok_or_else(|| other("map 6 produced no map pose"))?;
    assert_eq!(sampled.animated_tracks(), 0);
    assert_eq!(sampled.pose.node(37).rotation, None, "P_fire01");
    assert_eq!(sampled.pose.node(41).position, None, "spot_stove01");
    assert!(sampled.pose.node(45).rotation.is_some(), "WLD_hari01");
    Ok(())
}

#[test]
fn setonevalue_ignores_the_halt_bit_that_setvalues_obeys() -> io::Result<()> {
    let Some((scene, mut animation)) = map_six()? else {
        return Ok(());
    };
    let parsed =
        lycoris_formats::fas::parse(&animation, 65536, lycoris_formats::fas::Limits::default())?
            .ok_or_else(|| other("no animation"))?;
    let flags: Vec<_> = parsed
        .tracks
        .iter()
        .filter(|track| {
            matches!(
                track.name_bytes(),
                b"WLD_hari01" | b"P_fire01" | b"WLD_TL01" | b"Omni_c01"
            )
        })
        .map(|track| (track.offset + 0x10, track.flags | 0x10))
        .collect();
    assert_eq!(flags.len(), 4);
    drop(parsed);
    for (offset, flags) in flags {
        animation
            .get_mut(offset..offset + 4)
            .ok_or_else(|| other("track flags"))?
            .copy_from_slice(&flags.to_le_bytes());
    }
    let sampled = map_pose::sample_map_pose(
        &scene,
        Some(&animation),
        65536,
        lycoris_formats::fas::Limits::default(),
        34.29516,
        Some(407.0),
    )?
    .ok_or_else(|| other("no map pose"))?;
    assert!(
        sampled.pose.node(45).rotation.is_some(),
        "SetOneValue day object"
    );
    assert_eq!(
        sampled.pose.node(37).rotation,
        None,
        "SetValues halted object"
    );
    let rates = lycoris_render::lighting::sample_live_light_rates(
        Some(&animation),
        65536,
        lycoris_formats::fas::Limits::default(),
        34.29516,
        Some(407.0),
        &["WLD_TL01", "Omni_c01"],
    )?;
    assert!(
        rates.find("WLD_TL01").is_some(),
        "SetOneValue bypasses light halt"
    );
    assert!(
        rates.find("Omni_c01").is_none(),
        "SetValues respects light halt"
    );
    Ok(())
}

#[test]
fn direct_texture_frames_use_each_tracks_stage_clock_without_keys() -> io::Result<()> {
    let Some((scene, mut animation)) = map_six()? else {
        return Ok(());
    };
    let parsed =
        lycoris_formats::fas::parse(&animation, 65536, lycoris_formats::fas::Limits::default())?
            .ok_or_else(|| other("no animation"))?;
    let offsets: Vec<_> = parsed
        .tracks
        .iter()
        .filter(|track| {
            matches!(
                track.name_bytes(),
                b"WLD_hari01" | b"P_fire01" | b"EVA_DOOR02"
            )
        })
        .filter_map(|track| track.channels.first().map(|channel| channel.offset))
        .collect();
    assert_eq!(offsets.len(), 3);
    drop(parsed);
    for offset in offsets {
        let header = animation
            .get_mut(offset..offset + 32)
            .ok_or_else(|| other("channel header"))?;
        header[4..6].copy_from_slice(&36i16.to_le_bytes());
        header[6..8].copy_from_slice(&0i16.to_le_bytes());
        header[13] = 2;
        header[16..32].fill(0);
    }
    let sampled = map_pose::sample_map_pose(
        &scene,
        Some(&animation),
        65536,
        lycoris_formats::fas::Limits::default(),
        34.29516,
        Some(407.0),
    )?
    .ok_or_else(|| other("no map pose"))?;
    let writes = sampled.pose.texture_writes();
    assert!(
        writes
            .iter()
            .any(|write| write.node == 37 && write.value == 407.0)
    );
    assert!(
        writes
            .iter()
            .any(|write| write.node == 45 && write.value == sampled.day_frame)
    );
    assert!(!writes.iter().any(|write| write.node == 86));
    Ok(())
}

#[test]
fn fixture_map_channel_destination_audit() -> io::Result<()> {
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);

    for map in [1, 6, 754, 312, 490, 303, 500, 501] {
        let file = map_file(source.as_ref(), map)?.ok_or_else(|| other("fixture map missing"))?;
        let scene = files.read(
            &format!("{}/3~0", file.disk.0)
                .parse()
                .map_err(io::Error::other)?,
        )?;
        let animation = files.read(
            &format!("{}/4~0", file.disk.0)
                .parse()
                .map_err(io::Error::other)?,
        )?;
        let Some(pose) = map_pose::sample_map_pose(
            &scene,
            Some(&animation),
            65536,
            lycoris_formats::fas::Limits::default(),
            34.29516,
            Some(407.0),
        )?
        else {
            println!("map {map}: no SAF pose");
            continue;
        };
        println!("map {map}: {}", pose.summary());
        for diagnostic in pose.pose.diagnostics() {
            println!("map {map} diagnostic: {diagnostic:?}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "read-only original map SAF corpus audit"]
fn map_transform_order_census() -> io::Result<()> {
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    use std::collections::BTreeMap;
    let path =
        std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut parsed = 0;
    let mut mixed_position = 0;
    let mut mixed_rotation = 0;
    let mut partial_euler = 0;
    let mut errors = 0;
    let mut engine_rejected_versions = 0;
    let mut repeated_xyz = 0;

    for map in 0..1000 {
        let Some(file) = map_file(source.as_ref(), map)? else {
            continue;
        };
        let bytes = match files.read(
            &format!("{}/4~0", file.disk.0)
                .parse()
                .map_err(io::Error::other)?,
        ) {
            Ok(bytes) => bytes,
            Err(_) => continue,
        };
        let animation = match lycoris_formats::fas::parse(&bytes, 65536, Default::default()) {
            Ok(Some(animation)) => animation,
            Ok(None) => continue,
            Err(error) => {
                // CreateControllers0x0023E848 requires HFAS9; the29 retail
                // version8 attachments are rejected by the engine as well.
                if error.to_string() == "unsupported HFAS version 8" {
                    engine_rejected_versions += 1;
                    continue;
                }
                errors += 1;
                println!("map {map} parse refusal {error}");
                continue;
            }
        };
        parsed += 1;
        let mut rows: BTreeMap<Vec<u8>, Vec<(i16, u8)>> = BTreeMap::new();
        for track in &animation.tracks {
            let clock = MapTrackClock::for_name(&String::from_utf8_lossy(track.name_bytes()));
            if clock == MapTrackClock::Halted
                || (clock == MapTrackClock::MapAnimation && track.script_only())
            {
                continue;
            }
            let channels = rows.entry(track.name_bytes().to_vec()).or_default();
            channels.extend(
                track
                    .channels
                    .iter()
                    .map(|channel| (channel.type_id, channel.axis & 15)),
            );
        }
        for (name, channels) in rows {
            let name = String::from_utf8_lossy(&name);
            if channels.iter().any(|(kind, _)| matches!(kind, 0..=2))
                && channels.iter().any(|(kind, _)| matches!(kind, 10 | 11))
            {
                mixed_position += 1;
                println!("MIXED_POSITION map {map} {name} {channels:?}");
            }
            if channels
                .iter()
                .any(|(kind, _)| matches!(kind, 3..=6 | 309 | 336))
                && channels.iter().any(|(kind, _)| matches!(kind, 12 | 13))
            {
                mixed_rotation += 1;
                println!("MIXED_ROTATION map {map} {name} {channels:?}");
            }
            let axes: Vec<_> = channels
                .iter()
                .filter_map(|(kind, axis)| matches!(kind, 12 | 13).then_some(*axis))
                .collect();
            let (triples, remainder) = axes.as_chunks::<3>();
            if axes.len() > 3
                && remainder.is_empty()
                && triples.iter().all(|chunk| *chunk == [0, 1, 2])
            {
                repeated_xyz += 1;
                println!("REPEATED_XYZ map {map} {name} {channels:?}");
            }
            if !axes.is_empty()
                && (!remainder.is_empty() || triples.iter().any(|chunk| *chunk != [0, 1, 2]))
            {
                partial_euler += 1;
                println!("EULER_ORDER map {map} {name} {channels:?}");
            }
        }
    }
    println!(
        "TRANSFORM_CENSUS maps={parsed} mixed_position={mixed_position} mixed_rotation={mixed_rotation} euler_non_xyz={partial_euler} repeated_xyz={repeated_xyz} engine_rejected_version8={engine_rejected_versions} parse_errors={errors}"
    );
    assert_eq!(
        parsed, 856,
        "same original-source population as material census"
    );
    assert_eq!(errors, 0);
    assert_eq!(engine_rejected_versions, 29);
    Ok(())
}

#[test]
fn posed_map_world_matrices_match_both_console_states() -> io::Result<()> {
    let Some((scene, animation)) = map_six()? else {
        return Ok(());
    };
    for (frame, index, state, object) in [
        (407.0f32, 41usize, "map-006-event-early", 0x00913BF0usize),
        (407.0f32, 45usize, "map-006-event-early", 0x00915C10usize),
        (2031.0f32, 41usize, "map-006-event-late", 0x00913BF0usize),
        (2031.0f32, 45usize, "map-006-event-late", 0x00915C10usize),
    ] {
        let Some(ee) = super::common::reference_memory(state)? else {
            return Ok(());
        };
        let sampled = map_pose::sample_map_pose(
            &scene,
            Some(&animation),
            65536,
            lycoris_formats::fas::Limits::default(),
            34.29516,
            Some(frame),
        )?
        .ok_or_else(|| other("map scene has no pose"))?;
        let got = sampled
            .matrices
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(|| other("map node has no matrix"))?;
        for (lane, got) in got.world.iter().flatten().enumerate() {
            let start = object + 0x90 + lane * 4;
            let bytes = ee
                .get(start..start + 4)
                .ok_or_else(|| other("console matrix out of bounds"))?;
            let want =
                f32::from_le_bytes(bytes.try_into().map_err(|_| other("console matrix lane"))?);
            let tolerance = if lane % 4 == 3 { 1e-3 } else { 1e-6 };
            assert!(
                (got - want).abs() <= tolerance,
                "frame {frame} node {index} lane {lane}: Rust {got}, console {want}"
            );
        }
    }
    Ok(())
}

#[test]
fn back_to_back_duplicate_tracks_both_take_the_first_node_as_the_console_does() -> io::Result<()> {
    let Some((scene, animation)) = map_package(706)? else {
        return Ok(());
    };
    let sampled = map_pose::sample_map_pose(
        &scene,
        Some(&animation),
        65536,
        lycoris_formats::fas::Limits::default(),
        34.708_353_419_186_004,
        Some(1466.0),
    )?
    .ok_or_else(|| other("map 500 produced no map pose"))?;
    let duplicates: Vec<&map_pose::MapTrackRow> = sampled
        .rows
        .iter()
        .filter(|row| row.name == "WLD_light01")
        .collect();
    assert_eq!(
        duplicates.len(),
        2,
        "map 500's slot 4 carries two WLD_light01 tracks"
    );
    assert_eq!(
        duplicates.iter().map(|row| row.node).collect::<Vec<_>>(),
        vec![Some(103), Some(103)],
        " stores the matched index, so a back-to-back repeat rebinds it"
    );
    // The bound node carries the animated quad; the unbound twin carries the
    // constructor's 1.0 and is not reported as written at all.
    let bound = sampled.pose.node(103);
    assert!(bound.colour_rate_written);
    assert_eq!(
        bound.colour_rate.map(f32::to_bits),
        [0x3F7F_FFFF, 0x3F7F_FFFF, 0x3F7F_FFFF, 0x3F80_0000],
        "node 103 against the console's live renderer object+0x570"
    );
    let unbound = sampled.pose.node(106);
    assert!(
        !unbound.colour_rate_written,
        "node 106 is never bound, so nothing writes its colour rate"
    );
    assert_eq!(
        unbound.colour_rate.map(f32::to_bits),
        [0x3F80_0000; 4],
        "node 106 against the console's live renderer object+0x570"
    );
    Ok(())
}

#[test]
fn separated_duplicate_tracks_take_distinct_nodes_as_the_console_does() -> io::Result<()> {
    let Some((scene, animation)) = map_package(707)? else {
        return Ok(());
    };
    let sampled = map_pose::sample_map_pose(
        &scene,
        Some(&animation),
        65536,
        lycoris_formats::fas::Limits::default(),
        109.083_396_460_298_87,
        Some(192.0),
    )?
    .ok_or_else(|| other("map 501 produced no map pose"))?;
    for (name, tracks, nodes) in [
        ("WLD_light01", [45usize, 48], [152usize, 157]),
        ("WLD_light02", [81, 83], [242, 246]),
    ] {
        let rows: Vec<&map_pose::MapTrackRow> =
            sampled.rows.iter().filter(|row| row.name == name).collect();
        assert_eq!(
            rows.len(),
            2,
            "{name} is a duplicated track name in map 501"
        );
        assert_eq!(
            rows.iter().map(|row| row.track).collect::<Vec<_>>(),
            tracks.to_vec()
        );
        assert_eq!(
            rows.iter().map(|row| row.node).collect::<Vec<_>>(),
            nodes.map(Some).to_vec(),
            "{name}: the cursor was moved past the first hit, so the repeat takes the next node"
        );
        // Both nodes hold the animated quad on the console; an unbound node
        // would hold the constructor's 1.0 on every lane instead.
        let console = [0x405F_FFFEu32, 0x403F_FFFE, 0x3F7F_FFFE, 0x3F80_0000].map(f32::from_bits);
        for node in nodes {
            let posed = sampled.pose.node(node);
            assert!(posed.colour_rate_written, "node {node} was not bound");
            for (lane, (got, want)) in posed.colour_rate.iter().zip(&console).enumerate() {
                assert!(
                    (got - want).abs() <= want.abs() * 1e-6,
                    "{name} node {node} lane {lane}: Rust {got}, console {want}"
                );
            }
        }
    }
    Ok(())
}

/// Four representative archives cover duplicate animation node names and consecutive bindings to
/// the same node.
#[test]
fn the_duplicate_name_census_holds_for_the_two_topologies() -> io::Result<()> {
    for (disk, name, want) in [
        (705u32, "WLD_light01", vec![Some(55), Some(55)]),
        (877, "spot_lamp01a", vec![Some(84), Some(84)]),
        (730, "WLD_light01", vec![Some(171), Some(176)]),
        (1204, "WLD_light02", vec![Some(218), Some(232)]),
    ] {
        let Some((scene, animation)) = map_package(disk)? else {
            return Ok(());
        };
        // The binder alone, so a map whose *matrix* evaluation this stage
        // cannot finish still exercises the rule under test.
        let parsed = lycoris_formats::fas::parse(
            &animation,
            65536,
            lycoris_formats::fas::Limits::default(),
        )?
        .ok_or_else(|| other("map has no slot-4 animation"))?;
        let segments = lycoris_formats::chain::segments(&scene, 65536)?;
        let tree_segment = segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .ok_or_else(|| other("map has no FSS tree"))?;
        let tree = lycoris_formats::ssf::parse(tree_segment, 65536, 65536)?;
        let bindings = lycoris_render::pose::bind_tracks_cached(&tree, &parsed, 0)?;
        let got: Vec<Option<usize>> = parsed
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.name_bytes() == name.as_bytes())
            .filter_map(|(index, _)| bindings.tracks.get(index).map(|binding| binding.node))
            .collect();
        assert_eq!(got, want, "disk {disk} {name}");
    }
    Ok(())
}

#[test]
#[ignore = "read-only original map corpus census"]
fn duplicate_node_name_corpus_census() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let (mut maps, mut with_duplicates, mut driven, mut gated) = (0usize, 0usize, 0usize, 0usize);
    for map in 0u32..1000 {
        let Some(file) = lycoris_formats::datacenter::map_file(source.as_ref(), map)? else {
            continue;
        };
        let disk = file.disk.0;
        let (Ok(scene), Ok(bytes)) = (
            files.read(
                &format!("{disk}/3~0")
                    .parse()
                    .map_err(|e| other(&format!("{e}")))?,
            ),
            files.read(
                &format!("{disk}/4~0")
                    .parse()
                    .map_err(|e| other(&format!("{e}")))?,
            ),
        ) else {
            continue;
        };
        let Ok(Some(animation)) =
            lycoris_formats::fas::parse(&bytes, 65536, lycoris_formats::fas::Limits::default())
        else {
            continue;
        };
        let Ok(segments) = lycoris_formats::chain::segments(&scene, 65536) else {
            continue;
        };
        let Some(segment) = segments.iter().find(|s| s.magic == *b"FSS\0") else {
            continue;
        };
        let Ok(tree) = lycoris_formats::ssf::parse(segment, 65536, 65536) else {
            continue;
        };
        maps += 1;
        let mut by_name: std::collections::BTreeMap<&[u8], Vec<usize>> = Default::default();
        for (index, node) in tree.nodes.iter().enumerate() {
            if let Some(name) = node.name {
                let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
                by_name.entry(&name[..end.min(16)]).or_default().push(index);
            }
        }
        let duplicates: Vec<(&&[u8], &Vec<usize>)> =
            by_name.iter().filter(|(_, at)| at.len() > 1).collect();
        if duplicates.is_empty() {
            continue;
        }
        with_duplicates += 1;
        let bindings = lycoris_render::pose::bind_tracks_cached(&tree, &animation, 0)?;
        let mut lines = Vec::new();
        for (name, at) in &duplicates {
            let tracks: Vec<usize> = animation
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, track)| track.name_bytes() == **name)
                .map(|(index, _)| index)
                .collect();
            if tracks.is_empty() {
                continue;
            }
            let bound: std::collections::BTreeSet<usize> = tracks
                .iter()
                .filter_map(|track| bindings.tracks.get(*track).and_then(|b| b.node))
                .collect();
            lines.push(format!(
                "    {}: nodes {at:?}, {} track(s) -> {bound:?}",
                String::from_utf8_lossy(name),
                tracks.len()
            ));
        }
        if !lines.is_empty() {
            driven += 1;
            println!("map {map} (disk {disk}), {} nodes:", tree.nodes.len());
            for line in lines {
                println!("{line}");
            }
        }
        if animation
            .tracks
            .iter()
            .any(|track| track.channels.first().is_some_and(|c| c.slot >= 0xF0))
        {
            gated += 1;
            println!("map {map}: a track's first channel is a collision-name channel");
        }
    }
    println!(
        "maps with slot 3 and slot 4 = {maps}, with a duplicate node name = {with_duplicates}, \
         with an animated duplicate name = {driven}, with a 0xF0 first channel = {gated}"
    );
    Ok(())
}

/// Original USA map 840 binds the three block-distortion SAF writes to its
/// type-19 LFLB node. A changed filter control must also re-key prepared content.
#[test]
fn map_840_block_filter_channels_bind_and_change_pose_digest() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let scene = files.read(&"840/3~0".parse().map_err(io::Error::other)?)?;
    let animation = files.read(&"840/4~0".parse().map_err(io::Error::other)?)?;
    let first = map_pose::sample_map_pose(
        &scene,
        Some(&animation),
        65536,
        lycoris_formats::fas::Limits::default(),
        0.0,
        Some(0.0),
    )?
    .ok_or_else(|| other("map 840 block pose absent"))?;
    let mut name = [0; 16];
    name[..15].copy_from_slice(b"SpBlockFilter01");
    let play = lycoris_engine::world::map_object_animation::Frame {
        node: 21,
        name,
        frame: 100.0,
        written_this_run: true,
    };
    let active = map_pose::sample_map_pose_with_objects(
        &scene,
        Some(&animation),
        65536,
        lycoris_formats::fas::Limits::default(),
        0.0,
        Some(100.0),
        &[play],
    )?
    .ok_or_else(|| other("map 840 block play pose absent"))?;
    let bound = active
        .rows
        .iter()
        .find(|row| row.name == "SpBlockFilter01")
        .ok_or_else(|| other("SpBlockFilter01 track absent"))?;
    assert_eq!(bound.node, Some(21));
    let filter = active.pose.node(21).block_filter;
    assert_eq!(
        filter.first_wave,
        Some([4.0, 2.0, 0.0]),
        "row={bound:?} diagnostics={:?}",
        active.pose.diagnostics()
    );
    assert_eq!(filter.second_wave, Some([4.0, 2.0, 0.0]));
    assert!((filter.alpha.unwrap_or_default() - 0.866_666_7).abs() < 1e-6);
    assert_ne!(
        map_pose::pose_digest(&first.pose),
        map_pose::pose_digest(&active.pose)
    );
    assert_ne!(
        map_pose::pose_digest_parts(&first.pose).geometry,
        map_pose::pose_digest_parts(&active.pose).geometry
    );
    Ok(())
}
