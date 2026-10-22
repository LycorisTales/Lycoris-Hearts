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
