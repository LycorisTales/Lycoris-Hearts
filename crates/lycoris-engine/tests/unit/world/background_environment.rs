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
fn static_battle_seed_restore_preserves_raw_quad_and_current_controller() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let seed = [
        f32::from_bits(0x3ea6_a6a7),
        f32::from_bits(0x3ece_cecf),
        f32::from_bits(0x3f39_b9ba),
    ];
    world
        .map
        .environment
        .attach(resource(733), Some(static_source(seed)), true);
    world.map.environment_colour = Some(0x0012_3456);
    let raw = world.map.environment.raw_1460;
    world.script_environment_command(command(false, 0x0c, 0))?;
    world.map.environment.play(0, 30.0, None, [0.0; 3])?;
    world.map.environment.raw_1460 = [
        (-1.0f32).to_bits(),
        (-0.0f32).to_bits(),
        3.0f32.to_bits(),
        99.0f32.to_bits(),
    ];
    world.map.environment_colour = Some(0x0066_7788);
    let controller = world.map.environment.animation;
    // Duplicate push does not replace the first quad or clear word.
    world.script_environment_command(command(false, 0x0c, 0x80))?;
    assert_eq!(
        world.map.environment.lights.glare.unwrap().bytes_ac_af[3],
        0
    );
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.script_environment_command(command(true, 0x0c, 0))?;
    assert_eq!(world.map.environment.raw_1460, raw);
    assert_eq!(
        world.map.environment.manager_colour(),
        Some(raw.map(f32::from_bits))
    );
    assert_eq!(world.map.environment_colour, Some(0x0012_3456));
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x0012_3456)
    );
    assert_eq!(world.map.environment.animation, controller);
    assert_eq!(world.script_environment.unresolved_mask & 0x0c, 0);
    checkpoint.restore(&mut world)?;
    world.script_environment_command(command(true, 0x0c, 0))?;
    assert_eq!(world.map.environment.raw_1460, raw);
    Ok(())
}

#[test]
fn pop_ambient_clamps_only_rgb_preserving_signed_zero_and_manager_w() {
    let mut state = BackgroundEnvironment::default();
    state.manager_310[3] = 7.0f32.to_bits();
    let saved = AmbientSnapshot {
        raw_1460: [
            (-2.0f32).to_bits(),
            (-0.0f32).to_bits(),
            3.0f32.to_bits(),
            99.0f32.to_bits(),
        ],
        clear_14b0: 0,
    };
    state.restore_ambient(saved);
    assert_eq!(state.raw_1460, saved.raw_1460);
    assert_eq!(
        state.manager_310,
        [0, (-0.0f32).to_bits(), 3.0f32.to_bits(), 7.0f32.to_bits()]
    );
}

#[test]
fn light_snapshots_require_both_saved_and_current_presence() {
    let mut lights = LightSnapshot::default();
    let original = lights;
    assert_eq!(lights.glare.unwrap().colour_a8, 0x8080_8080);
    assert_eq!(lights.flare.unwrap().colour_a8, 0x00f0_f0f0);
    let saved = lights.push(2, 3);
    assert_eq!(lights.glare.unwrap().bytes_ac_af[3], 1);
    assert_eq!(lights.flare.unwrap().bytes_ac_af[3], 0);
    lights.glare = None;
    lights.flare.as_mut().unwrap().strength_a0 = 7.0f32.to_bits();
    saved.restore(&mut lights);
    assert_eq!(lights.glare, None);
    assert_eq!(lights.flare, original.flare);
    let absent = LightSnapshot {
        glare: None,
        flare: None,
    };
    let before = lights;
    absent.restore(&mut lights);
    assert_eq!(lights, before);
}

#[test]
fn detach_disables_light_gates_without_resetting_fields_or_ambient() -> io::Result<()> {
    let mut state = BackgroundEnvironment::default();
    state.raw_1460 = [1, 2, 3, 4];
    state.play(0, 30.0, Some([0.25; 3]), [1.0; 3])?;
    state.lights.push(2, 2);
    let anim = state.animation;
    let mut glare = state.lights.glare.unwrap();
    glare.bytes_ac_af[3] = 0;
    state.detach_primary();
    assert!(!state.lights.enabled());
    assert_eq!(state.lights.glare, Some(glare));
    assert_eq!(state.raw_1460, [1, 2, 3, 4]);
    assert_eq!(state.animation, anim);
    Ok(())
}

#[test]
fn ambient_get_value_keeps_native_time_zero_and_negative_duration_cancels() -> io::Result<()> {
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
fn zero_duration_has_exact_immediate_rgb_but_does_not_invent_scratch_fourth_lane() -> io::Result<()>
{
    let mut state = BackgroundEnvironment::default();
    state.play(0, 0.0, Some([0.25; 3]), [0.75; 3])?;
    assert_eq!(state.manager_colour().unwrap()[..3], [0.75; 3]);
    assert!(!state.ambient_quad_qualified);
    state.run(None);
    assert_eq!(
        state.raw_1460,
        [0.25f32.to_bits(), 0.25f32.to_bits(), 0.25f32.to_bits(), 0]
    );
    assert!(state.ambient_quad_qualified);
    Ok(())
}

#[test]
fn tracked_maps_keep_picture_sampler_and_partial_save_without_fatal() -> io::Result<()> {
    for map in [8, 754, 990] {
        let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
        let source = PreparedEnvironment {
            ambient_writer: true,
            ..static_source([0.2; 3])
        };
        world
            .map
            .environment
            .attach(resource(map), Some(source), true);
        world.map.environment.run(None);
        assert_eq!(world.map.environment.manager_colour(), None);
        world.script_environment_command(command(false, 0x0c, 0))?;
        assert!(world.script_environment.ambient.is_none());
        assert!(world.script_environment.lights.is_some());
        assert_eq!(world.script_environment.unresolved_mask & 0x0c, 4);
        world.script_environment_command(command(true, 0x0c, 0))?;
        assert_eq!(world.map.environment.manager_colour(), None);
    }
    Ok(())
}

#[test]
fn a_static_map_does_not_qualify_values_left_by_untracked_writers() {
    let mut state = BackgroundEnvironment::default();
    state.attach(
        resource(8),
        Some(PreparedEnvironment {
            ambient_writer: true,
            light_writer: true,
            ..static_source([0.25; 3])
        }),
        true,
    );
    state.run(None);
    state.detach_primary();
    let absent_seed = PreparedEnvironment {
        seed_rgb: None,
        ambient_writer: false,
        light_writer: false,
        glare_write: None,
        flare_write: None,
    };
    state.attach(resource(733), Some(absent_seed), true);
    assert_eq!(state.manager_colour(), None);
    assert!(!state.ambient_quad_qualified);
    assert!(!state.light_qualified);
    // An authored seed qualifies RGB and the untouched manager W, but no
    // source write has re-established the glare/flare strength fields.
    state.attach(resource(733), Some(static_source([0.5; 3])), true);
    assert_eq!(state.manager_colour(), Some([0.5, 0.5, 0.5, 1.0]));
    assert!(state.ambient_quad_qualified);
    assert!(!state.light_qualified);
}

#[test]
fn command59_mode15_cancels_background_owner_without_camera_mutation() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world
        .map
        .environment
        .play(0, 10.0, Some([0.25; 3]), [1.0; 3])?;
    let camera = world.camera_system.clone();
    world.ambient_colour_command(&DecodedCommand {
        offset: 0x8c4,
        header: 0x00f0_0259,
        opcode: 0x59,
        argument: 0xf0,
        operand_count: 2,
        keep_going: false,
        operands: vec![0, (-1.0f32).to_bits()],
    })?;
    assert!(world.map.environment.animation.is_none());
    assert_eq!(world.camera_system, camera);
    Ok(())
}

#[test]
fn unresolved_first_save_still_blocks_later_qualified_duplicate() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.map.environment.attach(
        resource(8),
        Some(PreparedEnvironment {
            ambient_writer: true,
            light_writer: true,
            ..static_source([0.25; 3])
        }),
        true,
    );
    world.map.environment.run(None);
    world.script_environment_command(command(false, 0x0c, 0))?;
    assert_eq!(world.script_environment.unresolved_mask & 0x0c, 0x0c);
    world
        .map
        .environment
        .attach(resource(733), Some(static_source([0.75; 3])), true);
    // Simulate an independently qualified later light writer. It cannot
    // retroactively qualify the earlier saved seven-field snapshot.
    world.map.environment.light_qualified = true;
    world.script_environment_command(command(false, 0x0c, 0x80))?;
    assert!(world.script_environment.ambient.is_none());
    assert!(world.script_environment.lights.is_none());
    assert!(!world.map.environment.lights.enabled());
    world.script_environment_command(command(true, 0x0c, 0))?;
    assert_eq!(
        world.map.environment.manager_colour(),
        Some([0.75, 0.75, 0.75, 1.0])
    );
    assert!(world.script_environment.is_pristine());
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
    // CreateTree's known manager copy is valid until the first SAF write.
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
fn background_ambient_uses_native_day_or_pre_advance_clock_and_obeys_halt() -> io::Result<()> {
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
        // Missing lineage is unqualified rather than borrowing another map.
        world.map.background_globals.clear();
        world.run_background(&mut assets, 1.0)?;
        assert_eq!(assets.frames.len(), 2);
        assert_eq!(world.map.environment.manager_colour(), None);
    }
    Ok(())
}

// Literal map494/archive700 FSS9 fields; source-hashed provider fixture below
// independently checks their preparation from the original USA scene bytes.
fn map494_flare() -> LightState {
    LightState {
        strength_a0: 0x3e99_999a,
        falloff_a4: 0x3f00_0000,
        colour_a8: 0x008c_8c8c,
        bytes_ac_af: [4, 0, 1, 1],
    }
}

#[test]
fn map494_fss_flare_survives_volty_save_duplicate_push_pop_and_checkpoint() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.map.environment.attach(
        resource(494),
        Some(PreparedEnvironment {
            ambient_writer: true,
            flare_write: Some(map494_flare()),
            ..static_source([0.25; 3])
        }),
        true,
    );
    assert_eq!(world.map.environment.lights.flare, Some(map494_flare()));
    assert!(world.map.environment.lights.enabled());
    let saved = world.map.environment.lights;
    // Jack script15 byte0040: control48000000 gives PushGF(0,0), not off.
    world.script_environment_command(command(false, 8, 0x4800_0000))?;
    assert_eq!(world.map.environment.lights, saved);
    assert_eq!(world.script_environment.lights, Some(saved));
    assert_eq!(world.script_environment.unresolved_mask & 8, 0);
    let changed = LightState {
        strength_a0: (-0.0f32).to_bits(),
        falloff_a4: 2.0f32.to_bits(),
        colour_a8: 0xdead_beef,
        bytes_ac_af: [8, 7, 6, 1],
    };
    world.map.environment.lights.glare = Some(changed);
    world.map.environment.lights.flare = Some(changed);
    // A later disable request cannot overwrite or replay an existing push.
    world.script_environment_command(command(false, 8, 0x100))?;
    assert_eq!(world.map.environment.lights.flare, Some(changed));
    assert_eq!(world.script_environment.lights, Some(saved));
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.script_environment_command(command(true, 8, 0))?;
    assert_eq!(world.map.environment.lights, saved);
    assert!(world.script_environment.is_pristine());
    checkpoint.restore(&mut world)?;
    world.script_environment_command(command(true, 8, 0))?;
    assert_eq!(world.map.environment.lights, saved);
    assert!(world.map.environment.lights.enabled());
    Ok(())
}

#[test]
fn fss_light_initialization_obeys_tree_lifetime_and_preserves_optional_owners() {
    let source = PreparedEnvironment {
        flare_write: Some(map494_flare()),
        ..static_source([0.25; 3])
    };
    let mut state = BackgroundEnvironment::default();
    let glare = state.lights.glare;
    state.attach(resource(494), Some(source), true);
    assert_eq!(
        state.lights.glare, glare,
        "no opcode8 leaves glare unchanged"
    );
    assert_eq!(state.lights.flare, Some(map494_flare()));
    state.lights.flare.as_mut().unwrap().strength_a0 = 0x3e00_0000;
    state.lights.flare.as_mut().unwrap().bytes_ac_af = [9, 8, 7, 0];
    let live = state.lights;
    state.attach(resource(494), Some(source), false);
    assert_eq!(
        state.lights, live,
        "existing tree does not execute FSS again"
    );
    state.attach(resource(494), Some(source), true);
    assert_eq!(state.lights.flare, Some(map494_flare()));
    state.detach_primary();
    let mut detached = map494_flare();
    detached.bytes_ac_af[3] = 0;
    assert_eq!(state.lights.flare, Some(detached));
    state.attach(resource(733), Some(static_source([0.5; 3])), true);
    assert_eq!(
        state.lights.flare,
        Some(detached),
        "no record does not reset fields"
    );
    state.attach(resource(494), Some(source), true);
    assert_eq!(
        state.lights.flare,
        Some(map494_flare()),
        "new FSS reenables flare"
    );
    state.lights.flare = None;
    state.attach(resource(494), Some(source), true);
    assert_eq!(
        state.lights.flare, None,
        "initialization cannot create a live owner"
    );
    state.attach(
        resource(8),
        Some(PreparedEnvironment {
            light_writer: true,
            ..source
        }),
        true,
    );
    assert!(!state.light_qualified);
    state.attach(resource(494), Some(source), true);
    assert!(
        !state.light_qualified,
        "one complete write cannot qualify the other unknown owner"
    );
}
