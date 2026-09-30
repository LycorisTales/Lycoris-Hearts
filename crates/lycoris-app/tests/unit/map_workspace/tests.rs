use super::*;

#[test]
fn the_maps_own_script_plays_resolve_the_consoles_own_ranges() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH does not exist");
        return Ok(());
    }
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    for (map, minutes, name, expected) in [
        (501u32, 20 * 60, "EVA_spotfx01", Some((75.0f32, 137.0f32))),
        // 750/1's gate, at the clock the workspace opens on.
        (548, DEFAULT_CLOCK_MINUTES, "EVA_gaimon", None),
    ] {
        let controls = EnvironmentControls {
            day_frame: day_frame_of_clock(minutes),
            ..EnvironmentControls::default()
        };
        let Some(prepared) = crate::map_view::prepare_map(
            source.as_ref(),
            map,
            &controls,
            DEFAULT_READ_LIMIT as usize,
        )?
        else {
            panic!("map {map} must be present in the source");
        };
        let mut animation = MapAnimation::default();
        animation.attach(&prepared, controls, PlayScanLimits::default());
        for note in animation.notes() {
            println!("map {map}: {note}");
        }
        animation.ticks = animation.settle_ticks();
        animation.resolve();
        println!(
            "map {map} at {}: {} play(s), settle {}, {} record(s)",
            clock_text(minutes),
            animation.plays().len(),
            animation.settle_ticks(),
            animation.frames().len()
        );
        for entry in animation.state.entries.iter().flatten() {
            println!(
                "  entry node {} {}..{} frame {} speed {} loops {:#06x} flags {:#06x}",
                entry.node,
                entry.start,
                entry.end,
                entry.frame,
                entry.speed,
                entry.loops,
                entry.flags
            );
        }
        let Some(pack) = animation.pack.as_ref() else {
            panic!("map {map} must decode PlayAnimation_sub1 metadata");
        };
        let node = pack
            .objects
            .iter()
            .position(|object| {
                let end = object.name.iter().position(|b| *b == 0).unwrap_or(16);
                &object.name[..end] == name.as_bytes()
            })
            .unwrap_or(usize::MAX);
        assert!(node != usize::MAX, "map {map} must carry {name}");
        println!(
            "  {name} is node {node} with {} section label(s): {:?}",
            pack.objects[node].sections.len(),
            pack.objects[node].sections
        );
        match expected {
            Some((start, end)) => {
                let entry = animation
                    .state
                    .entries
                    .iter()
                    .flatten()
                    .find(|entry| entry.node == node);
                let Some(entry) = entry else {
                    panic!("map {map}: {name} must hold a live play record");
                };
                assert!(
                    (entry.start - start).abs() < 1e-3 && (entry.end - end).abs() < 1e-3,
                    "map {map}: {name} resolved {}..{} and the console holds {start}..{end}",
                    entry.start,
                    entry.end
                );
            }
            None => {
                // The finite play has already emitted its end and freed its
                // record; the object keeps that frame for ever.
                let frame = animation
                    .frames()
                    .iter()
                    .find(|frame| frame.node == node)
                    .map(|frame| frame.frame);
                assert_eq!(frame, Some(450.0), "map {map}: {name}'s settled frame");
            }
        }
    }
    Ok(())
}

#[test]
fn the_clock_is_the_engines_own_day_frame() {
    // `hour*216000 + minute*3600`, divided by 43563.
    assert_eq!(clock_ticks(0), 0);
    assert_eq!(clock_ticks(13 * 60), 13 * HOUR_TICKS);
    assert_eq!(
        clock_ticks(13 * 60 + 30),
        13 * HOUR_TICKS + 30 * MINUTE_TICKS
    );

    assert!((day_frame_of_clock(0) - 0.0).abs() < 1e-6);
    let noon = day_frame_of_clock(12 * 60);
    assert!((noon - 59.50003).abs() < 1e-4, "noon is half a day: {noon}");
    assert_eq!(clock_text(DEFAULT_CLOCK_MINUTES), "13:00");
}

#[test]
fn a_day_frame_comes_back_as_the_minute_it_names() {
    for minutes in [0u32, 1, 59, 13 * 60, 23 * 60 + 59] {
        let frame = day_frame_of_clock(minutes);
        assert_eq!(
            clock_minutes_of_day_frame(frame),
            minutes,
            "day frame {frame} for {minutes} minutes"
        );
    }
}

#[test]
fn the_stand_table_is_a_count_then_twelve_byte_records() -> io::Result<()> {
    let mut data = Vec::new();
    data.extend_from_slice(b"RLF2");
    data.push(0); // group count
    data.push(0);
    data.extend_from_slice(&0u16.to_le_bytes()); // vertex count
    data.extend_from_slice(&16u32.to_le_bytes()); // vertex offset
    data.extend_from_slice(&16u32.to_le_bytes()); // stand offset
    // The table: count 2, four unread bytes, then two records.
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    for lane in [100i16, -200, 300, 1024, 2048, -512] {
        data.extend_from_slice(&lane.to_le_bytes());
    }
    for lane in [1i16, 2, 3, -32768i16, 0, 0] {
        data.extend_from_slice(&lane.to_le_bytes());
    }
    let stands = stand_positions(Some(&data), 255)?;
    assert_eq!(stands.len(), 2);
    assert_eq!(stands[0].authored, [100., -200., 300.]);
    let scale = f32::from_bits(STAND_ROTATION_SCALE_BITS);
    assert_eq!(stands[0].rotation[0], 1024. * scale);
    // 2048 units is exactly half a turn.
    assert!((stands[0].rotation[1] - std::f32::consts::PI).abs() < 1e-5);
    assert!(!stands[0].empty);

    assert!(stands[1].empty);
    Ok(())
}

#[test]
fn a_map_with_no_stand_table_is_not_an_error() -> io::Result<()> {
    let mut data = Vec::new();
    data.extend_from_slice(b"RLF2");
    data.extend_from_slice(&[0, 0]);
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(&16u32.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    assert!(stand_positions(Some(&data), 255)?.is_empty());
    assert!(stand_positions(None, 255)?.is_empty());
    Ok(())
}

#[test]
fn the_counter_is_one_ahead_of_the_frame_it_was_evaluated_at() {
    let mut animation = MapAnimation::default();
    assert_eq!(animation.counter(), 0.0);

    assert_eq!(animation.evaluated_frame(), None);
    animation.ticks = 409;
    assert_eq!(animation.counter(), 409.0);
    // `500_13 - 1 - Room` holds 408 and was drawn at 407.
    assert_eq!(animation.evaluated_frame(), Some(408.0));
}

#[test]
fn a_look_at_matrix_points_its_z_column_at_the_target() -> io::Result<()> {
    let world = look_at([0., 0., 0.], [0., 0., 10.])?;
    assert!((world[2][2] - 1.0).abs() < 1e-6);
    assert!(world[0][2].abs() < 1e-6);
    assert!(world[1][2].abs() < 1e-6);
    // The eye is the translation column.
    let world = look_at([1., 2., 3.], [1., 2., 13.])?;
    assert_eq!([world[0][3], world[1][3], world[2][3]], [1., 2., 3.]);
    Ok(())
}

#[test]
fn a_degenerate_look_at_is_refused_rather_than_invented() {
    assert!(look_at([1., 2., 3.], [1., 2., 3.]).is_err());

    let Ok(world) = look_at([0., 0., 0.], [0., 10., 0.]) else {
        panic!("MakeLookAtMatrix's vertical arm must resolve");
    };
    assert!((world[1][2] - 1.0).abs() < 1e-6, "+Z points at the target");
}

#[test]
fn the_node_tree_hides_a_subtree_and_gives_every_override_back() {
    let mut tree = NodeTree {
        rows: vec![
            row(0, 0, None),
            row(0, 1, Some(0)),
            row(0, 2, Some(1)),
            row(0, 3, None),
        ],
        ..NodeTree::default()
    };
    tree.set_visible(0, 1, false);
    assert!(tree.operator_hidden(0, 1));
    assert!(tree.operator_hidden(0, 2), "the child follows its parent");
    assert!(!tree.operator_hidden(0, 3));
    assert_eq!(tree.operator_hidden_nodes(), vec![(0, 1), (0, 2)]);
    assert!(tree.rows()[2].hidden.operator);
    tree.show_all();
    assert!(tree.operator_hidden_nodes().is_empty());
    tree.isolate(0, 1);
    assert_eq!(tree.operator_hidden_nodes(), vec![(0, 0), (0, 3)]);
}

fn row(tree_index: usize, node_index: u32, parent: Option<u32>) -> NodeRow {
    NodeRow {
        tree_index,
        node_index,
        parent,
        name: None,
        category: 0,
        node_type: 1,
        object_flags: 0,
        channels: 0,
        halted: false,
        hidden: HiddenBy::default(),
    }
}
