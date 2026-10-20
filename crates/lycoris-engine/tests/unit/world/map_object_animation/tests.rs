use super::*;
fn state() -> State {
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"node");
    let mut state = State::default();
    state.attach(Arc::new(Pack {
        map: 1,
        duration: 100.0,
        objects: vec![Object {
            name,
            eligible: true,
            children: Vec::new(),
            sections: vec![(0.0, 0.0), (5.0, 1.0), (60.0, 2.0)],
        }],
    }));
    state
}
#[test]
fn authored_door_command_has_two_floats_and_tracks_character_rate() -> io::Result<()> {
    use crate::{
        commands::DecodedCommand,
        world::{EventAssets, PlaybackPolicy, World},
    };
    use lycoris_core::GameBuild;
    struct Door(Arc<Pack>);
    impl EventAssets for Door {
        fn map_object_animation_pack(&mut self, _: u32) -> io::Result<Option<Arc<Pack>>> {
            Ok(Some(self.0.clone()))
        }
    }
    let mut name = [0; 16];
    name[..10].copy_from_slice(b"EVA_DOOR22");
    let pack = Arc::new(Pack {
        map: 740,
        duration: 180.0,
        objects: vec![Object {
            name,
            eligible: true,
            children: Vec::new(),
            sections: Vec::new(),
        }],
    });
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(740);
    world.slot_defaults = (1, 0);
    let command = DecodedCommand {
        offset: 1416,
        header: 0x800f0745,
        opcode: 0x45,
        argument: 0x0f,
        operand_count: 7,
        keep_going: true,
        operands: vec![0x8002, 0x5f415645, 0x524f4f44, 0x3232, 0, 0, 0x43340000],
    };
    // The night door talk (map 560 script 100) names its door through the
    // slot default (Command45 name mode 2, no name words): same play.
    let mut by_default = World::new(GameBuild::Usa, PlaybackPolicy::default());
    by_default.map.displayed = Some(740);
    by_default.slot_defaults = (1, 0);
    let default_command = DecodedCommand {
        header: 0x8017_0345,
        argument: 0x17,
        operand_count: 3,
        operands: vec![0x8002, 0, 0x43340000],
        ..command.clone()
    };
    assert!(by_default.background_object_animation(
        &mut Door(pack.clone()),
        &default_command,
        Some(name),
    )?);
    assert_eq!(
        by_default.map.object_animation.entries[62].and_then(|entry| entry.sync_character),
        Some((1, 0))
    );
    assert!(world.background_object_animation(&mut Door(pack), &command, None)?);
    let state = &mut world.map.object_animation;
    assert_eq!(
        state.entries[62].and_then(|entry| entry.sync_character),
        Some((1, 0))
    );
    state.run_with_character_rate(1.0, true, |number, variant| {
        assert_eq!((number, variant), (1, 0));
        Some(2.0)
    });
    assert_eq!(state.frames[0].frame, 1.0);
    state.run_with_character_rate(1.0, true, |_, _| None);
    assert_eq!(state.frames[0].frame, 2.0); // Native missing-character fallback1.
    state.set_speed(b"EVA_DOOR22", 0, 0.5);
    assert_eq!(
        state.entries[62].and_then(|entry| entry.sync_character),
        None
    );
    state.run_with_character_rate(1.0, true, |_, _| Some(100.0));
    assert_eq!(state.frames[0].frame, 2.5);
    Ok(())
}

#[test]
fn section_start_last_free_and_end_hold_follow_0028dcb8_00287b30() -> io::Result<()> {
    let mut state = state();
    state.play(b"node", 0x10, 1.0, 2.0, 1.0, 0)?;
    assert_eq!(state.entries[62].map(|e| e.frame), Some(4.0));
    state.run(1.0, true);
    assert_eq!(state.frames[0].frame, 5.0);
    for _ in 0..55 {
        state.run(1.0, true);
    }
    assert!(state.entries.iter().all(Option::is_none));
    assert_eq!(state.frames[0].frame, 60.0);
    state.run(1.0, true);
    assert_eq!(state.frames[0].frame, 60.0);
    assert!(!state.frames[0].written_this_run);
    Ok(())
}
#[test]
fn restart_residual_and_finish_stop_follow_0028dc90_00287ae8_0028d83c() -> io::Result<()> {
    let mut state = state();
    state.play(b"node", 0, 0.0, 10.0, 25.0, 2)?;
    state.run(1.0, true);
    state.run(1.0, true);
    assert_eq!(
        state.entries[62].map(|e| (e.frame, e.loops)),
        Some((5.0, 1))
    );
    state.play(b"node", 0, 0.0, 50.0, 1.0, 0)?;
    assert_eq!(state.entries[62].map(|e| e.end), Some(10.0));
    state.stop(b"node", 1);
    state.run(1.0, true);
    assert_eq!(state.frames[0].frame, 10.0);
    assert!(state.entries[62].is_none());
    state.play(b"node", 0, 0.0, 10.0, 1.0, u16::MAX)?;
    state.play(b"node", 8, 5.0, 10.0, 1.0, u16::MAX)?;
    state.run(1.0, true);
    assert_eq!(state.frames[0].frame, 5.0);
    Ok(())
}
#[test]
fn halt_speed_stop_and_checkpoint_preserve_frame_00287940_0028da3c() -> io::Result<()> {
    let mut state = state();
    state.play(b"node", 0, 0.0, 10.0, 1.0, 0)?;
    state.run(1.0, true);
    let checkpoint = state.clone();
    state.run(9.0, false);
    assert_eq!(state, checkpoint);
    state.set_speed(b"node", 0, 0.5);
    state.run(1.0, true);
    assert_eq!(state.frames[0].frame, 0.5);
    state.stop(b"node", 0);
    state.run(1.0, true);
    assert_eq!(state.frames[0].frame, 0.5);
    state = checkpoint;
    state.run(1.0, true);
    assert_eq!(state.frames[0].frame, 1.0);
    state.clear();
    assert!(state.frames.is_empty());
    Ok(())
}

#[test]
fn recursive_section_play_skips_controllerless_subtree_and_continues_siblings() -> io::Result<()> {
    fn object(name: &[u8], children: Vec<usize>, sections: Vec<(f32, f32)>) -> Object {
        let mut stored = [0; 16];
        stored[..name.len()].copy_from_slice(name);
        Object {
            name: stored,
            eligible: true,
            children,
            sections,
        }
    }
    let mut state = State::default();
    state.attach(Arc::new(Pack {
        map: 1,
        duration: 100.0,
        objects: vec![
            object(
                b"root",
                vec![1, 3],
                vec![(0.0, 10.0), (1.0, 20.0), (2.0, 30.0)],
            ),
            object(b"no-controller", vec![2], Vec::new()),
            object(b"skipped-child", Vec::new(), vec![(0.0, 10.0), (5.0, 20.0)]),
            object(
                b"sibling",
                Vec::new(),
                vec![(0.0, 10.0), (70.0, 20.0), (90.0, 30.0)],
            ),
        ],
    }));
    // USA0x278590..598 skips this entire subtree. A recursive caller at
    // 0x2786F8 ignores the child's0 return and visits its next sibling.
    state.play(b"no-controller", 0x12, 10.0, 20.0, 1.0, 0)?;
    assert!(state.entries.iter().all(Option::is_none));
    state.play(b"root", 0x12, 10.0, 20.0, 1.0, 0)?;
    assert_eq!(
        state
            .entries
            .iter()
            .flatten()
            .map(|entry| entry.node)
            .collect::<Vec<_>>(),
        [3, 0]
    );
    for _ in 0..=70 {
        state.run(1.0, true);
    }
    assert!(state.entries.iter().all(Option::is_none));
    assert!(!state.frames.iter().any(|frame| matches!(frame.node, 1 | 2)));
    assert_eq!(
        state
            .frames
            .iter()
            .find(|frame| frame.node == 0)
            .map(|frame| frame.frame),
        Some(1.0)
    );
    assert_eq!(
        state
            .frames
            .iter()
            .find(|frame| frame.node == 3)
            .map(|frame| frame.frame),
        Some(70.0)
    );
    state.play(b"root", 0x12, 20.0, 30.0, 1.0, 0)?;
    for _ in 0..=15 {
        state.run(1.0, true);
    }
    assert_eq!(
        state
            .frames
            .iter()
            .find(|frame| frame.node == 0)
            .map(|frame| frame.frame),
        Some(2.0)
    );
    assert_eq!(
        state
            .frames
            .iter()
            .find(|frame| frame.node == 3)
            .map(|frame| frame.frame),
        Some(85.0)
    );
    Ok(())
}
