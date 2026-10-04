use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    checkpoint::WorldState,
    commands::request::{EffectCommand, EngineRequest, RequestOrigin},
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;

fn source_command(offset: usize, raw: [u8; 12]) -> DecodedCommand {
    let header = u32::from_le_bytes(raw[..4].try_into().unwrap());
    DecodedCommand::from_instruction(&lycoris_formats::evd::Instruction {
        offset,
        header,
        operands: &raw[4..],
    })
    .unwrap()
}

fn tenth() -> DecodedCommand {
    // Actual USA event500/script3 byteF5C; EVD identity is verified by the
    // separate source test, not by this 12-byte handler fixture.
    source_command(
        0xf5c,
        [
            0x68, 0x02, 0x01, 0x00, 0xcd, 0xcc, 0xcc, 0x3d, 0x01, 0x00, 0x10, 0x00,
        ],
    )
}
fn one() -> DecodedCommand {
    source_command(
        0x110c,
        [0x68, 0x02, 0x01, 0x80, 0x00, 0x00, 0x80, 0x3f, 0, 0, 0, 0],
    )
}
fn admission(event_serial: u64, queue_primary: bool) -> SwapAdmission {
    SwapAdmission {
        event_serial,
        source_generation: 1,
        source_tick: 40,
        prepared_identity: [7; 32],
        native_field: 1,
        queue_primary,
    }
}

fn persistence_only() -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: 0x0002_0268,
        opcode: 0x68,
        argument: 2,
        operand_count: 2,
        keep_going: false,
        operands: vec![0x0202, 0.3f32.to_bits()],
    }
}

#[test]
fn native_db_dimensions_require_main_loop_proof_without_installing_aa() -> io::Result<()> {
    let mut owner = GlobalVisualState::default();
    assert_eq!(owner.native_dimensions(), None);
    owner.config = Some(CopyConfig::ordinary(true));
    assert_eq!(owner.native_dimensions(), None);
    owner.config = None;
    owner.install_persistence_main_loop(ORDINARY_USA_PERSISTENCE)?;
    let before = owner.clone();
    assert_eq!(
        owner.native_dimensions(),
        Some(NativeDimensions {
            draw: [576, 416],
            display: [640, 224],
            progressive: false,
        })
    );
    assert_eq!(owner, before);
    assert!(!owner.source_qualified_video());
    assert_eq!(owner.config, None);
    assert!(owner.plans.iter().all(Option::is_none));
    assert_eq!(owner.main_loop, None);

    owner.install_config(CopyConfig::ordinary(true))?;
    assert_eq!(
        owner.native_dimensions(),
        Some(NativeDimensions {
            draw: [576, 416],
            display: [640, 448],
            progressive: true,
        })
    );
    assert_eq!(owner.video_provider, None);
    // A foreign descriptor must not turn into ordinary dimensions by default.
    owner.config.as_mut().unwrap().draw_width = 640;
    assert_eq!(owner.native_dimensions(), None);
    Ok(())
}

#[test]
fn retail_cpu_persistence_initialization_is_independent_idempotent_and_atomic() -> io::Result<()> {
    let mut owner = GlobalVisualState::default();
    assert!(owner.install_persistence_main_loop(ORDINARY_USA_PERSISTENCE)?);
    assert_eq!(
        owner.persistence,
        Some(persistence::PersistenceState::ordinary_main_loop())
    );
    assert!(owner.source_qualified_persistence());
    assert!(!owner.source_qualified_video());
    assert_eq!(owner.config, None);
    assert_eq!(owner.video_provider, None);
    let mut flags = 0x95;
    assert!(owner.command(&persistence_only(), &mut flags)?);
    assert_eq!(
        owner.persistence.unwrap().capture_coefficient_bits,
        0.3f32.to_bits()
    );
    assert_eq!(flags, 0x95);
    let stored = owner.clone();
    assert!(!owner.install_persistence_main_loop(ORDINARY_USA_PERSISTENCE)?);
    assert_eq!(owner, stored);
    assert_eq!(
        owner
            .install_persistence_main_loop([0; 32])
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(owner, stored);
    owner.install_virtual_gs(ORDINARY_USA_VIRTUAL_GS)?;
    assert_eq!(owner.persistence, stored.persistence);
    assert!(owner.source_qualified_video());
    Ok(())
}

#[test]
fn retail_bootstrap_requires_source_receipt_and_cpp_does_not_admit_aa() -> io::Result<()> {
    struct Assets(Option<[u8; 32]>);
    impl EventAssets for Assets {
        fn persistence_main_loop_identity(&self) -> Option<[u8; 32]> {
            self.0
        }
    }
    let qualified = Assets(Some(ORDINARY_USA_PERSISTENCE));
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    assert!(!world.install_native_persistence_main_loop(&qualified)?);
    assert!(world.global_visual.is_pristine());
    world.field_active = true;
    assert!(
        world.install_field_application_task(crate::world::application::TaskArtifact {
            number: 2,
            disk: 28,
            overlay_index: 3,
            sha256: "structural-fixture-alone-is-not-main-loop-proof".into(),
            decoded: vec![1, 2, 3].into(),
        })
    );
    assert!(!world.install_native_persistence_main_loop(&Assets(None))?);
    assert!(world.global_visual.is_pristine());
    world.build = GameBuild::Japan;
    assert!(!world.install_native_persistence_main_loop(&qualified)?);
    world.build = GameBuild::Usa;
    assert!(world.install_native_persistence_main_loop(&qualified)?);
    world.application.flags_174 = 1;
    let request = |command| {
        EngineRequest::Effect(EffectCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 2,
                mode: 1,
                script: 1,
            },
            command,
        })
    };
    world.execute(&mut Assets(None), request(persistence_only()))?;
    assert_eq!(world.application.flags_174, 1);
    assert_eq!(
        world
            .global_visual
            .persistence
            .unwrap()
            .capture_coefficient_bits,
        0.3f32.to_bits()
    );
    assert!(!world.global_visual.source_qualified_video());
    let stored = world.global_visual.clone();
    for mut command in [tenth(), persistence_only()] {
        if command.argument == 2 {
            command.argument = 3;
            command.operands.splice(0..0, [0.1f32.to_bits(), 0]);
            command.operand_count = 4;
        }
        let error = world
            .execute(&mut Assets(None), request(command))
            .unwrap_err();
        assert!(error.to_string().contains("CB10d"));
        assert_eq!(world.global_visual, stored);
        assert_eq!(world.application.flags_174, 1);
    }
    let digest = world.seeded_digest("cpp-only".into());
    let checkpoint = WorldState::capture(&world);
    world.global_visual.persistence.as_mut().unwrap().enabled = false;
    assert_ne!(world.seeded_digest("cpp-only".into()), digest);
    checkpoint.restore(&mut world)?;
    assert_eq!(world.global_visual, stored);
    assert_eq!(world.seeded_digest("cpp-only".into()), digest);
    assert!(!world.install_native_persistence_main_loop(&qualified)?);
    Ok(())
}

#[test]
fn shipped_raw_stores_preserve_map_busy_and_ignore_the_second_word() -> io::Result<()> {
    let mut owner = GlobalVisualState::default();
    let mut flags = 0x95;
    assert!(owner.command(&tenth(), &mut flags)?);
    assert_eq!(
        (owner.blend_bits, owner.enabled, flags),
        (0x3dcc_cccd, true, 0x97)
    );
    assert!(owner.rebuild_requested);
    let mut changed_unread = tenth();
    changed_unread.operands[1] = u32::MAX;
    let mut other = GlobalVisualState::default();
    let mut other_flags = 0x95;
    other.command(&changed_unread, &mut other_flags)?;
    assert_eq!(owner, other);
    assert_eq!(flags, other_flags);
    assert_eq!(one().keep_going, true);
    owner.command(&one(), &mut flags)?;
    assert_eq!((owner.blend_bits, owner.writer_serial), (0x3f80_0000, 2));
    Ok(())
}

#[test]
fn map241_zero_persistence_control_has_no_store_and_ignores_trailing_operands() -> io::Result<()> {
    let command = DecodedCommand {
        offset: 0,
        header: 0x0022_0668,
        opcode: 0x68,
        argument: 0x22,
        operand_count: 6,
        keep_going: false,
        operands: vec![0, 0x3e4c_cccd, 0x43c8_0000, 0, 0xc248_0000, 0],
    };
    let mut owner = GlobalVisualState::default();
    let before = owner.clone();
    let mut flags = 0x95;
    assert!(command_persistence_is_noop(&command));
    assert!(!owner.command(&command, &mut flags)?);
    assert_eq!(owner, before);
    assert_eq!(flags, 0x95);

    let mut combined = tenth();
    combined.argument = 3;
    combined.operands.extend([0, u32::MAX]);
    combined.operand_count = 4;
    assert!(command_persistence_is_noop(&combined));
    assert!(owner.command(&combined, &mut flags)?);
    assert_eq!(owner.blend_bits, 0x3dcc_cccd);
    assert_eq!(owner.writer_serial, 1);
    assert_eq!(flags, 0x97);
    combined.operands[2] = 1;
    let before = owner.clone();
    assert_eq!(
        owner.command(&combined, &mut flags).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(owner, before);
    Ok(())
}

#[test]
fn old_packet_is_queued_before_rebuild_and_pending_writes_remain_distinct() -> io::Result<()> {
    let mut owner = GlobalVisualState::default();
    owner.install_config(CopyConfig::ordinary(true))?;
    let mut flags = 1; // Concurrent native map wait.
    owner.command(&tenth(), &mut flags)?;
    let first = owner.main_loop_swap(admission(1, true), &mut flags)?;
    let old = first.queued.unwrap();
    assert_eq!(
        (
            old.plan.generation,
            old.plan.coefficient,
            old.plan.enabled,
            old.field
        ),
        (1, 0, false, 0)
    );
    assert_eq!(
        first.rebuilt,
        RebuildResult::Built {
            generation: 2,
            bank: 1
        }
    );
    assert_eq!(flags, 1);
    let second = owner
        .main_loop_swap(admission(2, true), &mut flags)?
        .queued
        .unwrap();
    assert_eq!((second.plan.generation, second.plan.coefficient), (2, 12));
    owner.command(&one(), &mut flags)?;
    assert_eq!(
        owner.plans[usize::from(owner.active_bank)]
            .unwrap()
            .coefficient,
        12
    );
    let third = owner
        .main_loop_swap(admission(3, true), &mut flags)?
        .queued
        .unwrap();
    assert_eq!(third.plan.coefficient, 12);
    let fourth = owner
        .main_loop_swap(admission(4, true), &mut flags)?
        .queued
        .unwrap();
    assert_eq!(fourth.plan.coefficient, 128);
    assert_eq!(flags, 1);
    Ok(())
}

#[test]
fn main_loop_keeps_old_swap_packet_before_task_writes_and_grants_no_copy() -> io::Result<()> {
    let mut owner = GlobalVisualState::default();
    owner.install_config(CopyConfig::ordinary(false))?;
    let mut flags = 1;
    let first = owner.begin_main_loop(&mut flags)?;
    assert_eq!(first.serial, 1);
    assert!(!first.swap_plan.unwrap().enabled);
    assert_eq!(first.rebuilt, RebuildResult::NotRequested);
    owner.command(&tenth(), &mut flags)?; // task callback, after this loop's rebuild
    assert_eq!(
        owner.plans[usize::from(owner.active_bank)]
            .unwrap()
            .blend_bits,
        0
    );
    let next = owner.begin_main_loop(&mut flags)?;
    assert!(!next.swap_plan.unwrap().enabled);
    assert_eq!(
        owner.plans[usize::from(owner.active_bank)]
            .unwrap()
            .coefficient,
        12
    );
    assert_eq!(flags, 1);
    owner.command(&one(), &mut flags)?;
    let third = owner.begin_main_loop(&mut flags)?;
    assert_eq!(third.swap_plan.unwrap().coefficient, 12);
    assert_eq!(
        owner.plans[usize::from(owner.active_bank)]
            .unwrap()
            .coefficient,
        128
    );
    assert_eq!(owner.copy_serial, 0);
    assert_eq!(owner.event_serial, 0);
    assert_eq!(owner.last_queued, None);
    assert_eq!(owner.main_loop, Some(third));
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.global_visual = owner.clone();
    let checkpoint = WorldState::capture(&world);
    world.global_visual.main_loop = None;
    checkpoint.restore(&mut world)?;
    assert_eq!(world.global_visual, owner);
    Ok(())
}

#[test]
fn main_loop_refuses_unqualified_coefficient_without_losing_request_or_bank() -> io::Result<()> {
    let mut owner = GlobalVisualState::default();
    owner.install_config(CopyConfig::ordinary(false))?;
    let mut flags = 1;
    let mut command = tenth();
    command.operands[0] = f32::NAN.to_bits();
    owner.command(&command, &mut flags)?;
    let before = owner.clone();
    let flags_before = flags;
    assert_eq!(
        owner.begin_main_loop(&mut flags).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(owner, before);
    assert_eq!(flags, flags_before);
    Ok(())
}

#[test]
fn zero_reset_no_buffer_and_suppressed_swap_obey_native_request_lifecycle() -> io::Result<()> {
    for bits in [0, 0x8000_0000] {
        let mut owner = GlobalVisualState::default();
        let mut command = tenth();
        command.operands[0] = bits;
        let mut flags = 0xff;
        owner.command(&command, &mut flags)?;
        assert_eq!(owner.blend_bits, bits);
        assert!(!owner.enabled);
        let boundary = owner.main_loop_swap(admission(1, false), &mut flags)?;
        assert_eq!(boundary.rebuilt, RebuildResult::NoBuffer);
        assert!(boundary.queued.is_none());
        assert_eq!(flags, 0xfd); // Clear only rebuild bit1.
    }
    let mut owner = GlobalVisualState::default();
    owner.install_config(CopyConfig::ordinary(true))?;
    let mut flags = 0x81;
    owner.command(&tenth(), &mut flags)?;
    owner.main_loop_swap(admission(1, false), &mut flags)?;
    assert_eq!(owner.copy_serial, 0);
    assert_eq!(owner.build_serial, 2);
    owner.reset_parameter(&mut flags)?;
    assert_eq!((owner.blend_bits, owner.enabled, flags), (0, false, 0x83));
    owner.main_loop_swap(admission(2, false), &mut flags)?;
    assert_eq!(
        owner.plans[usize::from(owner.active_bank)]
            .unwrap()
            .blend_bits,
        0
    );
    assert_eq!(flags, 0x81);
    for config in [
        CopyConfig {
            antialias_buffer: false,
            ..CopyConfig::ordinary(true)
        },
        CopyConfig {
            draw_width: 0,
            ..CopyConfig::ordinary(true)
        },
        CopyConfig {
            draw_height: -1,
            ..CopyConfig::ordinary(true)
        },
    ] {
        let mut unavailable = GlobalVisualState::default();
        unavailable.install_config(config)?;
        unavailable.command(&tenth(), &mut flags)?;
        assert_eq!(
            unavailable
                .main_loop_swap(admission(1, false), &mut flags)?
                .rebuilt,
            RebuildResult::NoBuffer
        );
        assert!(!unavailable.rebuild_requested);
    }
    Ok(())
}

#[test]
fn ordinary_packet_keeps_native_absolute_xy_rtz_and_full_raw_signed_zero() -> io::Result<()> {
    let plan = CopyPlan::compile(CopyConfig::ordinary(true), 0x3dcc_cccd, 1, 0)?;
    assert_eq!(plan.coefficient, 12);
    // RTZ at the absolute 27648 origin: step=RTZ(5120/9). The ninth
    // endpoint is 32767.998..., and later sums use the next exponent's
    // 1/256 lattice. A uniform 640/576 rescale loses this seam.
    let endpoints = [
        568, 1137, 1706, 2275, 2844, 3413, 3982, 4551, 5119, 5688, 6257, 6826, 7395, 7964, 8533,
        9102, 9671, 10239,
    ];
    assert_eq!(plan.strips.map(|strip| strip.x1), endpoints);
    for index in 1..COPY_STRIPS {
        assert_eq!(plan.strips[index - 1].x1, plan.strips[index].x0);
    }
    let negative_zero = CopyPlan::compile(CopyConfig::ordinary(true), 0x8000_0000, 2, 1)?;
    assert_eq!(negative_zero.blend_bits, 0x8000_0000);
    assert!(!negative_zero.enabled);
    Ok(())
}

#[test]
fn unsupported_extended_cpersistence_interlaced_and_event_gaps_are_atomic() -> io::Result<()> {
    for bits in [
        1,
        0x007f_ffff,
        0x7fc0_1234,
        0x7f80_0000,
        0xbf80_0000,
        0x4000_0000,
    ] {
        assert_eq!(
            CopyPlan::compile(CopyConfig::ordinary(true), bits, 1, 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
    let mut owner = GlobalVisualState::default();
    let mut flags = 1;
    let mut combined = tenth();
    combined.argument = 3;
    let before = owner.clone();
    assert_eq!(
        owner.command(&combined, &mut flags).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(owner, before);
    assert_eq!(flags, 1);
    owner.install_config(CopyConfig::ordinary(false))?;
    let before = owner.clone();
    assert_eq!(
        owner
            .main_loop_swap(admission(1, true), &mut flags)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(owner, before);
    let mut owner = GlobalVisualState::default();
    owner.install_config(CopyConfig::ordinary(true))?;
    let before = owner.clone();
    assert!(
        owner
            .main_loop_swap(admission(2, true), &mut flags)
            .is_err()
    );
    assert_eq!(owner, before);
    owner.main_loop_swap(admission(1, true), &mut flags)?;
    let before = owner.clone();
    assert!(
        owner
            .main_loop_swap(admission(1, true), &mut flags)
            .is_err()
    );
    assert_eq!(owner, before);
    Ok(())
}

#[test]
fn world_preview_checkpoint_and_digest_keep_raw_pending_active_and_queued_state() -> io::Result<()>
{
    struct Assets;
    impl EventAssets for Assets {}
    let policy = PlaybackPolicy {
        accuracy: AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new(GameBuild::Usa, policy);
    world.application.flags_174 = 0x81;
    world
        .global_visual
        .install_config(CopyConfig::ordinary(true))?;
    world.execute(
        &mut Assets,
        EngineRequest::Effect(EffectCommand {
            origin: RequestOrigin {
                tick: 4182,
                slot: 2,
                mode: 3,
                script: 3,
            },
            command: tenth(),
        }),
    )?;
    world
        .global_visual
        .main_loop_swap(admission(1, true), &mut world.application.flags_174)?;
    world.execute(
        &mut Assets,
        EngineRequest::Effect(EffectCommand {
            origin: RequestOrigin {
                tick: 4344,
                slot: 2,
                mode: 3,
                script: 3,
            },
            command: one(),
        }),
    )?;
    let pending = world.global_visual.clone();
    let digest = world.seeded_digest("base".into());
    let checkpoint = WorldState::capture(&world);
    world
        .global_visual
        .reset_parameter(&mut world.application.flags_174)?;
    assert_ne!(world.seeded_digest("base".into()), digest);
    checkpoint.restore(&mut world)?;
    assert_eq!(world.global_visual, pending);
    assert_eq!(world.seeded_digest("base".into()), digest);
    assert_eq!(world.application.flags_174, 0x83);
    assert_eq!(
        world.global_visual.plans[usize::from(world.global_visual.active_bank)]
            .unwrap()
            .coefficient,
        12
    );
    assert_eq!(world.global_visual.last_queued.unwrap().plan.coefficient, 0);
    Ok(())
}

#[test]
fn strict_shipped_aa_and_cpersistence_remain_guarded_before_any_store() -> io::Result<()> {
    struct Assets;
    impl EventAssets for Assets {}
    for argument in [1, 2, 3] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.application.flags_174 = 1;
        let mut command = tenth();
        command.argument = argument;
        let error = world
            .execute(
                &mut Assets,
                EngineRequest::Effect(EffectCommand {
                    origin: RequestOrigin {
                        tick: 4182,
                        slot: 2,
                        mode: 3,
                        script: 3,
                    },
                    command,
                }),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("CB10d"));
        assert!(world.global_visual.is_pristine());
        assert_eq!(world.application.flags_174, 1);
    }
    let mut noop = tenth();
    noop.argument = 0;
    assert!(crate::accuracy_guards::known_native_noop(&noop));
    assert_eq!(crate::accuracy_guards::command_gap(&noop), None);
    Ok(())
}

#[test]
fn qualified_ordinary_usa_admits_raw_setter_but_keeps_other_forms_guarded() -> io::Result<()> {
    struct Assets;
    impl EventAssets for Assets {}
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .global_visual
        .install_virtual_gs(ORDINARY_USA_VIRTUAL_GS)?;
    world.application.flags_174 = 1;
    let request = |command| {
        EngineRequest::Effect(EffectCommand {
            origin: RequestOrigin {
                tick: 4182,
                slot: 2,
                mode: 1,
                script: 3,
            },
            command,
        })
    };
    world.execute(&mut Assets, request(tenth()))?;
    assert_eq!(world.global_visual.blend_bits, 0.1f32.to_bits());
    assert_eq!(world.application.flags_174, 3);
    world
        .global_visual
        .begin_main_loop(&mut world.application.flags_174)?;
    assert_eq!(
        world
            .global_visual
            .main_loop
            .unwrap()
            .swap_plan
            .unwrap()
            .coefficient,
        0
    );
    assert_eq!(
        world.global_visual.plans[usize::from(world.global_visual.active_bank)]
            .unwrap()
            .coefficient,
        12
    );
    world.execute(&mut Assets, request(one()))?;
    assert!(world.global_visual.rebuild_requested);
    assert_eq!(
        world.global_visual.plans[usize::from(world.global_visual.active_bank)]
            .unwrap()
            .coefficient,
        12
    );
    let cut = WorldState::capture(&world);
    let pending = world.global_visual.clone();
    world
        .global_visual
        .begin_main_loop(&mut world.application.flags_174)?;
    assert_eq!(
        world
            .global_visual
            .main_loop
            .unwrap()
            .swap_plan
            .unwrap()
            .coefficient,
        12
    );
    assert_eq!(
        world.global_visual.plans[usize::from(world.global_visual.active_bank)]
            .unwrap()
            .coefficient,
        128
    );
    cut.restore(&mut world)?;
    assert_eq!(world.global_visual, pending);
    for (argument, bits) in [
        (2, 0.1f32.to_bits()),
        (3, 0.1f32.to_bits()),
        (1, f32::NAN.to_bits()),
        (1, 1),
        (1, 1.1f32.to_bits()),
    ] {
        let mut command = tenth();
        command.argument = argument;
        command.operands[0] = bits;
        let before = world.global_visual.clone();
        let flags = world.application.flags_174;
        let error = world.execute(&mut Assets, request(command)).unwrap_err();
        assert!(error.to_string().contains("CB10d"));
        assert_eq!(world.global_visual, before);
        assert_eq!(world.application.flags_174, flags);
    }
    world.build = GameBuild::Japan;
    let before = world.global_visual.clone();
    assert!(
        world
            .execute(&mut Assets, request(tenth()))
            .unwrap_err()
            .to_string()
            .contains("CB10d")
    );
    assert_eq!(world.global_visual, before);
    Ok(())
}

#[test]
fn native_startup_qualifies_host_aa_without_console_video_and_reuses_the_same_owner()
-> io::Result<()> {
    struct Assets;
    impl EventAssets for Assets {
        fn native_video_main_loop_identity(&self) -> Option<[u8; 32]> {
            Some(ORDINARY_USA_VIRTUAL_GS)
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert!(!world.install_native_persistence_main_loop(&Assets)?);
    assert!(world.global_visual.is_pristine());
    world.application.installed = true;
    assert!(world.install_native_persistence_main_loop(&Assets)?);
    assert!(world.global_visual.source_qualified_host_aa());
    assert!(world.global_visual.source_qualified_aa());
    assert!(!world.global_visual.source_qualified_video());
    assert_eq!(world.global_visual.event_serial, 0);
    assert_eq!(world.global_visual.copy_serial, 0);
    assert!(world.global_visual.source_qualified_persistence());
    let mut prior_coefficient = 0;
    // USA e247#4.1/3 +148,+208,+230 and e301#4.1/3 +2A4.
    for (bits, coefficient) in [
        (0x3ecc_cccd, 51),
        (0x3f4c_cccd, 102),
        (0, 0),
        (0x3f00_0000, 64),
        (0, 0),
    ] {
        let mut command = tenth();
        command.header = 0x8001_0268;
        command.argument = 1;
        command.operand_count = 2;
        command.operands = vec![bits, 0];
        world.execute(
            &mut Assets,
            EngineRequest::Effect(EffectCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 4,
                    script: 3,
                },
                command,
            }),
        )?;
        world
            .global_visual
            .begin_main_loop(&mut world.application.flags_174)?;
        assert_eq!(
            world
                .global_visual
                .main_loop
                .unwrap()
                .swap_plan
                .unwrap()
                .coefficient,
            prior_coefficient
        );
        assert_eq!(
            world.global_visual.plans[usize::from(world.global_visual.active_bank)]
                .unwrap()
                .coefficient,
            coefficient
        );
        let before = world.global_visual.clone();
        assert!(!world.install_native_persistence_main_loop(&Assets)?);
        assert_eq!(
            world.global_visual, before,
            "repeated capability admission cannot rebuild or erase history"
        );
        let cut = WorldState::capture(&world);
        world
            .global_visual
            .begin_main_loop(&mut world.application.flags_174)?;
        cut.restore(&mut world)?;
        assert_eq!(world.global_visual, before);
        prior_coefficient = coefficient;
    }
    Ok(())
}

#[test]
fn startup_rejects_an_invalid_video_receipt_without_partially_installing_persistence() {
    struct Assets;
    impl EventAssets for Assets {
        fn persistence_main_loop_identity(&self) -> Option<[u8; 32]> {
            Some(ORDINARY_USA_PERSISTENCE)
        }

        fn native_video_main_loop_identity(&self) -> Option<[u8; 32]> {
            Some([0; 32])
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.application.installed = true;
    let before = world.global_visual.clone();
    let error = world
        .install_native_persistence_main_loop(&Assets)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(world.global_visual, before);
}

#[test]
fn native_reference_video_requires_explicit_pre_run_promotion_and_is_not_downgraded()
-> io::Result<()> {
    let mut owner = GlobalVisualState::default();
    assert!(owner.install_host_aa(ORDINARY_USA_VIRTUAL_GS)?);
    assert!(owner.source_qualified_host_aa());
    let config = owner.config;
    let plans = owner.plans;
    owner.install_virtual_gs(ORDINARY_USA_VIRTUAL_GS)?;
    assert!(owner.source_qualified_video());
    assert!(!owner.source_qualified_host_aa());
    assert_eq!(owner.config, config);
    assert_eq!(owner.plans, plans);
    let native = owner.clone();
    assert!(!owner.install_host_aa(ORDINARY_USA_VIRTUAL_GS)?);
    assert_eq!(owner, native);

    let mut host = GlobalVisualState::default();
    host.install_host_aa(ORDINARY_USA_VIRTUAL_GS)?;
    host.begin_main_loop(&mut 0)?;
    let before = host.clone();
    assert!(host.install_virtual_gs(ORDINARY_USA_VIRTUAL_GS).is_err());
    assert_eq!(host, before);
    assert!(host.install_host_aa([0; 32]).is_err());
    assert_eq!(host, before);
    Ok(())
}

#[test]
fn tiny_positive_host_aa_retains_enabled_zero_coefficient_and_old_packet_after_restore()
-> io::Result<()> {
    let mut owner = GlobalVisualState::default();
    owner.install_host_aa(ORDINARY_USA_VIRTUAL_GS)?;
    let mut flags = 0;
    let mut command = tenth();
    command.operands[0] = (1.0f32 / 256.0).to_bits();
    owner.command(&command, &mut flags)?;
    let phase = owner.begin_main_loop(&mut flags)?;
    assert!(phase.swap_plan.is_some_and(|plan| !plan.enabled));
    let before = owner.clone();
    let phase = owner.begin_main_loop(&mut flags)?;
    let plan = phase
        .swap_plan
        .ok_or_else(|| io::Error::other("missing host AA packet"))?;
    assert!(plan.enabled);
    assert_eq!(plan.coefficient, 0);
    owner = before;
    assert_eq!(owner.begin_main_loop(&mut flags)?.swap_plan, Some(plan));
    assert_eq!((owner.event_serial, owner.copy_serial), (0, 0));
    Ok(())
}
