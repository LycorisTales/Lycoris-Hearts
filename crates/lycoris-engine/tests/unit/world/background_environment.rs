use super::*;
use crate::world::{PlaybackPolicy, clock::Command11};
use lycoris_core::GameBuild;

fn resource(map: u32) -> MapResource {
    MapResource {
        map,
        serial: 7,
        disk: None,
    }
}
fn static_source(seed: [f32; 3]) -> PreparedEnvironment {
    PreparedEnvironment {
        seed_rgb: Some(seed.map(f32::to_bits)),
        ambient_writer: false,
        light_writer: false,
        glare_write: None,
        flare_write: None,
    }
}
fn command(pop: bool, mask: u32, control: u32) -> Command11 {
    super::super::clock::command_11(&DecodedCommand {
        offset: 0x40,
        header: 0x8000_0211 | ((pop as u32) << 16),
        opcode: 0x11,
        argument: pop as u8,
        operand_count: 2,
        keep_going: true,
        operands: vec![mask, control],
    })
    .unwrap()
}

#[test]
fn ambient_value_keeps_time_zero_and_negative_duration_cancels() -> io::Result<()> {
    let mut state = BackgroundEnvironment::default();
    state.attach(resource(733), Some(static_source([0.2, 0.4, 0.6])), true);
    state.play(0, 30.0, None, [1.0; 3])?;
    for _ in 0..60 {
        state.run(None);
    }
    assert_eq!(
        state.raw_1460,
        [0.2f32.to_bits(), 0.4f32.to_bits(), 0.6f32.to_bits(), 0]
    );
    assert!(state.animation.is_some());
    state.play(0, -1.0, None, [0.0; 3])?;
    assert!(state.animation.is_none());
    let retained = state.raw_1460;
    state.run(None);
    assert_eq!(state.raw_1460, retained);
    Ok(())
}

#[test]
fn animated_ambient_save_restores_full_quad_without_rewinding_its_live_writer() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.map.environment.attach(
        resource(494),
        Some(PreparedEnvironment {
            ambient_writer: true,
            ..static_source([0.2; 3])
        }),
        true,
    );
    // The tree build's known manager copy is valid until the first SAF write.
    assert!(world.map.environment.ambient_quad_qualified);
    let saved = [0.328125f32, 0.328125, 0.328125, 1.65625].map(f32::to_bits);
    let later = [0.5f32, 0.5, 0.5, 5.0].map(f32::to_bits);
    let next = [0.25f32, 0.25, 0.25, 0.0].map(f32::to_bits);
    world.map.environment.run(Some(saved));
    world.map.environment_colour = Some(0x0012_3456);
    world.script_environment_command(command(false, 4, 0))?;
    assert_eq!(world.script_environment.unresolved_mask & 4, 0);
    world.map.environment.run(Some(later));
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.script_environment_command(command(true, 4, 0))?;
    assert_eq!(world.map.environment.raw_1460, saved);
    assert_eq!(
        world.map.environment.manager_colour(),
        Some([0.328125, 0.328125, 0.328125, 1.0])
    );
    world.map.environment.run(Some(next));
    assert_eq!(world.map.environment.raw_1460, next);
    checkpoint.restore(&mut world)?;
    world.script_environment_command(command(true, 4, 0))?;
    assert_eq!(world.map.environment.raw_1460, saved);

    // Live script1518 wins after SAF; cancellation reveals the current SAF,
    // and Pop neither deletes nor rewinds either source controller.
    world.map.environment.play(0, 30.0, None, [0.0; 3])?;
    world.map.environment.run(Some(later));
    assert_eq!(
        world.map.environment.raw_1460,
        [saved[0], saved[1], saved[2], 0]
    );
    world.map.environment.play(0, -1.0, None, [0.0; 3])?;
    world.map.environment.run(Some(next));
    assert_eq!(world.map.environment.raw_1460, next);
    Ok(())
}

#[test]
fn unowned_ambient_quad_push_still_saves_and_restores_the_clear_colour() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.map.environment.attach(
        resource(754),
        Some(PreparedEnvironment {
            ambient_writer: true,
            ..static_source([0.2; 3])
        }),
        true,
    );
    // A run without a usable SAF quad leaves the ambient colour to the
    // live sampler.
    world.map.environment.run(None);
    assert!(!world.map.environment.ambient_quad_qualified);
    let live = world.map.environment.raw_1460;
    world.map.environment_colour = Some(0x0012_3456);
    world.script_environment_command(command(false, 4, 0))?;
    assert_eq!(world.script_environment.unresolved_mask & 4, 4);
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.clock.save_environment_partial")
    );
    // The ambient push's flag bit 4 keeps the first save across a repeat push.
    world.map.environment_colour = Some(0x00ab_cdef);
    world.script_environment_command(command(false, 4, 0))?;
    world.script_environment_command(command(true, 4, 0))?;
    // The pop's environment colour restore does not depend on the quad; the
    // quad keeps its live value and its usable flag.
    assert_eq!(world.map.environment_colour, Some(0x0012_3456));
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x0012_3456)
    );
    assert_eq!(world.map.environment.raw_1460, live);
    assert!(!world.map.environment.ambient_quad_qualified);
    assert!(world.script_environment.is_pristine());
    Ok(())
}

#[test]
fn background_ambient_uses_the_day_or_pre_advance_clock_and_obeys_halt() -> io::Result<()> {
    use crate::background::{BackgroundSlot, BackgroundSlots};
    use crate::world::{EventAssets, background_global};
    struct Assets {
        frames: Vec<f32>,
    }
    impl EventAssets for Assets {
        fn sample_background_ambient_quad(
            &mut self,
            map: u32,
            frame: f32,
        ) -> io::Result<Option<[u32; 4]>> {
            assert_eq!(map, 494);
            self.frames.push(frame);
            Ok(Some([frame, 0.5, 0.25, frame + 1.0].map(f32::to_bits)))
        }
    }
    for flags in [0u8, 2] {
        let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
        let resource = resource(494);
        world.map.slots =
            BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
                map: if index == 0 { 494 } else { 0 },
                status: if index == 0 { 0x1040 } else { 0 },
                flags: 0,
                resource: (index == 0).then_some(resource),
            }));
        world.map.displayed = Some(494);
        let mut raw = [0u8; 0x34];
        raw[..4].copy_from_slice(b"RBAD");
        raw[0x30] = flags;
        let prepared = background_global::PreparedRbad::from_decoded(Some(&raw))?;
        background_global::attach_owner(&mut world.map.background_globals, resource, &prepared)?;
        world
            .map
            .background_globals
            .get_mut(&resource.serial)
            .unwrap()
            .phase_offset = 0.5;
        world.map.environment.attach(
            resource,
            Some(PreparedEnvironment {
                ambient_writer: true,
                ..static_source([0.2; 3])
            }),
            true,
        );
        world.map.animation.setting_map();
        world.map.animation.frame = 40.0;
        world.map.world_clock.set_counter(0, 130_689);
        let mut assets = Assets { frames: Vec::new() };
        world.run_background(&mut assets, 1.0)?;
        assert_eq!(assets.frames, [if flags == 0 { 3.5 } else { 40.0 }]);
        assert_eq!(world.map.animation.frame, 41.0);
        let retained = world.map.environment.raw_1460;
        world.map.animation.set_halt(0x10, 0x10);
        world.map.world_clock.set_counter(0, 174_252);
        world.run_background(&mut assets, 1.0)?;
        assert_eq!(assets.frames.len(), 1);
        assert_eq!(world.map.environment.raw_1460, retained);
        assert_eq!(world.map.animation.frame, 41.0);
        world.map.animation.set_halt(0, 0xff);
        world.run_background(&mut assets, 1.0)?;
        assert_eq!(assets.frames[1], if flags == 0 { 4.5 } else { 41.0 });
        assert_eq!(
            world.map.environment.raw_1460[0],
            assets.frames[1].to_bits()
        );
        // Missing lineage leaves the quad unusable rather than borrowing another map.
        world.map.background_globals.clear();
        world.run_background(&mut assets, 1.0)?;
        assert_eq!(assets.frames.len(), 2);
        assert_eq!(world.map.environment.manager_colour(), None);
    }
    Ok(())
}
