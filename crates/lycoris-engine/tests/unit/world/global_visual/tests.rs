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
