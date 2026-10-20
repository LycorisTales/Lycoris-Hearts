//! P00: native owner misses must not become unsupported effects.
use lycoris_core::GameBuild;
use lycoris_engine::{
    accuracy::{AccuracyPolicy, UnsupportedBehavior},
    commands::{
        DecodedCommand,
        request::{
            AudioCommand, BackgroundCommand, CameraCommand, EffectCommand, EngineRequest,
            RequestOrigin,
        },
    },
    world::{
        EventAssets, PlaybackPolicy, World,
        map_display::{self, ObjectRate},
    },
};
use std::{io, sync::Arc};

#[derive(Default)]
struct OwnerAssets {
    group: Option<bool>,
    node: Option<bool>,
    track: Option<bool>,
    display: Option<Arc<map_display::Pack>>,
}
impl EventAssets for OwnerAssets {
    fn map_display_pack(&mut self, _map: u32) -> io::Result<Option<Arc<map_display::Pack>>> {
        Ok(self.display.clone())
    }
    fn landscape_group_exists(
        &mut self,
        _map: u32,
        _kind: u8,
        _id: u8,
    ) -> io::Result<Option<bool>> {
        Ok(self.group)
    }
    fn background_node_exists(&mut self, _map: u32, _name: &[u8; 16]) -> io::Result<Option<bool>> {
        Ok(self.node)
    }
    fn camera_animation_track_exists(
        &mut self,
        _map: u32,
        _camera: Option<lycoris_engine::world::camera::SceneCameraName>,
        _target: Option<lycoris_engine::world::camera::SceneCameraName>,
        _mode: u8,
    ) -> io::Result<Option<bool>> {
        Ok(self.track)
    }
}
fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 24,
        header: u32::from(opcode) | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    }
}
fn origin() -> RequestOrigin {
    RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 0,
        script: 1,
    }
}
fn strict_world() -> World {
    World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..PlaybackPolicy::default()
        },
    )
}
fn finding(error: &io::Error) -> &str {
    error
        .get_ref()
        .and_then(|source| source.downcast_ref::<UnsupportedBehavior>())
        .expect("typed accuracy refusal")
        .finding
        .as_str()
}
#[test]
fn landscape_position_requires_the_native_group_lookup_to_hit() -> io::Result<()> {
    let request = EngineRequest::Background(BackgroundCommand {
        origin: origin(),
        command: command(0x49, 1, &[7, 1, 2, 3]),
    });
    for group in [Some(false), Some(true), None] {
        let mut world = strict_world();
        world.map.displayed = Some(4);
        let mut assets = OwnerAssets {
            group,
            ..Default::default()
        };
        let result = world.execute(&mut assets, request.clone());
        if group == Some(false) {
            result?;
            assert_eq!(world.stats().requests_executed, 1);
        } else {
            assert_eq!(
                finding(&result.unwrap_err()),
                if group == Some(true) { "CB10a" } else { "IN01" }
            );
        }
    }
    Ok(())
}
/// A background handler of Root, the lamp `EVA_Lt01` with its child
/// `EVA_Lt02`, and an unrelated `Tree`, all type-1 renderer objects.
fn lamp_pack(map: u32) -> Arc<map_display::Pack> {
    use lycoris_engine::auto_rate_named::{
        AutoRateModelLayout, AutoRateModelNode, AutoRateNodeClass,
    };
    let node = |name: &[u8], parent: Option<u32>, children: Vec<u32>| {
        let mut fixed = [0; 16];
        fixed[..name.len()].copy_from_slice(name);
        AutoRateModelNode {
            name: fixed,
            class: AutoRateNodeClass::Renderer,
            node_type: 1,
            category: 0,
            parent,
            children,
        }
    };
    let root = AutoRateModelNode {
        class: AutoRateNodeClass::Ignored,
        node_type: 0,
        ..node(b"Root", None, vec![1, 3])
    };
    Arc::new(map_display::Pack {
        map,
        nodes: Vec::new(),
        volumes: Vec::new(),
        descendants: vec![Vec::new(); 4],
        auto_rate: AutoRateModelLayout {
            nodes: vec![
                root,
                node(b"EVA_Lt01", Some(0), vec![2]),
                node(b"EVA_Lt02", Some(1), Vec::new()),
                node(b"Tree", Some(0), Vec::new()),
            ],
        },
    })
}
#[test]
fn named_auto_rate_plays_on_each_named_scene_object() -> io::Result<()> {
    // Map 46/49/120 script 256's lamp: transparency slot 0 with byte 3 bit 6,
    // so EVA_Lt01's children fade with it.
    let lamp = |duration: u32, to: f32| {
        EngineRequest::Background(BackgroundCommand {
            origin: origin(),
            command: command(
                0x4d,
                2,
                &[
                    0x4000_0040,
                    duration,
                    u32::from_le_bytes(*b"EVA_"),
                    u32::from_le_bytes(*b"Lt01"),
                    0,
                    0,
                    to.to_bits(),
                ],
            ),
        })
    };
    let mut world = strict_world();
    world.map.displayed = Some(4);
    // Without the scene handler's layout the walk is not qualified.
    let unowned = world.execute(&mut OwnerAssets::default(), lamp(0, 0.0));
    assert_eq!(finding(&unowned.unwrap_err()), "IN01");
    let mut assets = OwnerAssets {
        display: Some(lamp_pack(4)),
        ..Default::default()
    };
    world.execute(&mut assets, lamp(0, 0.0))?;
    assert_eq!(world.map.object_display.alphas(), vec![(1, 0.0), (2, 0.0)]);
    world.execute(&mut assets, lamp(200, 1.0))?;
    for _ in 0..100 {
        world.map.object_display.run(None, &[], 1.0);
    }
    let alphas = world.map.object_display.alphas();
    assert_eq!(
        alphas.iter().map(|row| row.0).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert!(
        alphas.iter().all(|row| (row.1 - 99.0 / 200.0).abs() < 1e-5),
        "Run100 must sample the counter before its increment: {alphas:?}"
    );
    // 811/7's instant grey on a named plane leaves RGB on that object only.
    let grey = EngineRequest::Background(BackgroundCommand {
        origin: origin(),
        command: command(
            0x4d,
            2,
            &[
                0x2,
                0,
                u32::from_le_bytes(*b"Tree"),
                0,
                0,
                0,
                0.5f32.to_bits(),
                0.5f32.to_bits(),
                0.5f32.to_bits(),
            ],
        ),
    });
    world.execute(&mut assets, grey)?;
    assert_eq!(
        world.map.object_display.object_rates(),
        vec![ObjectRate {
            node: 3,
            colour: [0.5; 3],
            visibility: None,
            scale: None,
        }]
    );
    Ok(())
}
#[test]
fn character_sound_requires_a_live_attached_source() -> io::Result<()> {
    let request = EngineRequest::Audio(AudioCommand {
        origin: origin(),
        command: command(0x75, 0x40, &[0, 24, 0]),
    });
    let mut world = strict_world();
    world.slot_defaults = (53, 0);
    world.execute(&mut OwnerAssets::default(), request.clone())?;
    let id = match world.actors.create(53, 0, None, 0)? {
        lycoris_engine::actors::CreateOutcome::Created(id) => id,
        other => panic!("{other:?}"),
    };
    world.execute(&mut OwnerAssets::default(), request.clone())?;
    world.actors.get_mut(id).unwrap().data_attached = true;
    assert_eq!(
        finding(
            &world
                .execute(&mut OwnerAssets::default(), request)
                .unwrap_err()
        ),
        "MA02"
    );
    Ok(())
}

#[test]
fn camera_animation_refuses_only_a_resolved_or_unanswered_track() -> io::Result<()> {
    let request = EngineRequest::Camera(CameraCommand {
        origin: origin(),
        command: command(0x53, 0xc0, &[]),
    });
    for track in [Some(false), Some(true), None] {
        let mut world = strict_world();
        world.map.displayed = Some(4);
        let mut assets = OwnerAssets {
            track,
            ..Default::default()
        };
        let result = world.execute(&mut assets, request.clone());
        if track == Some(false) {
            result?;
        } else {
            assert_eq!(
                finding(&result.unwrap_err()),
                if track == Some(true) { "CB03" } else { "IN01" }
            );
        }
    }
    Ok(())
}

#[test]
fn interpreter_predispatch_defers_named_rate_and_character_se_to_world() -> io::Result<()> {
    for candidate in [
        crate::common::command(
            0x4d,
            2,
            &[2, 40, u32::from_le_bytes(*b"Tree"), 0, 0, 0, 0, 0, 0],
        ),
        crate::common::command(0x75, 0x40, &[0, 24, 0]),
    ] {
        let mut words = vec![0, 0];
        words.extend(candidate);
        words.extend(crate::common::command(0x10, 0, &[501 | (1 << 16)]));
        words.extend(crate::common::command(0x00, 0, &[]));
        let mut session = crate::common::session_with(
            crate::common::evd(&words),
            crate::common::FactsAssets::default(),
            GameBuild::Debug,
            PlaybackPolicy {
                accuracy: AccuracyPolicy::Strict,
                ..PlaybackPolicy::default()
            },
        )?;
        for _ in 0..3 {
            session.run()?;
        }
        assert!(session.interpreter().flags.get(501));
    }
    Ok(())
}

#[test]
fn cleared_default_name_takes_the_native_global_speed() -> io::Result<()> {
    // Command4B 2D5330: name mode 2 with status bit 7 clear passes a null
    // name, so SetAnimationSpeed applies to the background like mode 0.
    let request = EngineRequest::Background(BackgroundCommand {
        origin: origin(),
        command: command(0x4b, 2, &[0x3f80_0000]),
    });
    let mut world = strict_world();
    world.map.displayed = Some(4);
    world.execute(&mut OwnerAssets::default(), request)?;
    assert_eq!(world.map.animation.speed, 1.0);
    Ok(())
}

#[test]
fn generic_strict_fallback_keeps_proven_noops_and_stops_unknown_admission() -> io::Result<()> {
    for candidate in [
        crate::common::command(0x18, 0, &[0]),
        crate::common::command(0x0a, 0, &[]),
    ] {
        let mut words = vec![0, 0];
        words.extend(candidate);
        words.extend(crate::common::command(0x10, 0, &[501 | (1 << 16)]));
        words.extend(crate::common::command(0x00, 0, &[]));
        let mut session = crate::common::session_with(
            crate::common::evd(&words),
            crate::common::FactsAssets::default(),
            GameBuild::Debug,
            PlaybackPolicy {
                accuracy: AccuracyPolicy::Strict,
                ..PlaybackPolicy::default()
            },
        )?;
        for _ in 0..3 {
            session.run()?;
        }
        assert!(session.interpreter().flags.get(501));
    }
    let mut words = vec![0, 0];
    words.extend(crate::common::command(0x1f, 0, &[0x3f80_0000]));
    words.extend(crate::common::command(0x00, 0, &[]));
    let mut session = crate::common::session_with(
        crate::common::evd(&words),
        crate::common::FactsAssets::default(),
        GameBuild::Debug,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..PlaybackPolicy::default()
        },
    )?;
    let error = session.run().expect_err("pause admission has no owner");
    assert_eq!(finding(&error), "SC21");
    Ok(())
}

#[test]
fn auto_rate_cleared_default_name_takes_the_background_wide_path() -> io::Result<()> {
    // Command_4d 2D4DA8: mode 2 with status bit 7 clear passes a NULL name,
    // so the colour arm walks the whole handler as mode 0 does.
    let request = EngineRequest::Background(BackgroundCommand {
        origin: origin(),
        command: command(0x4d, 4, &[2, 40, 0, 0, 0]),
    });
    let mut world = strict_world();
    world.execute(&mut OwnerAssets::default(), request.clone())?; // no displayed map
    world.map.displayed = Some(4);
    world.execute(&mut OwnerAssets::default(), request)?;
    assert!(world.map.auto_rate.colour_is_working(0));
    // A non-colour element on that NULL-name path stays unowned.
    let transparency = EngineRequest::Background(BackgroundCommand {
        origin: origin(),
        command: command(0x4d, 4, &[0x40, 40, 0]),
    });
    let refused = world.execute(&mut OwnerAssets::default(), transparency);
    assert_eq!(finding(&refused.unwrap_err()), "CB05");
    Ok(())
}

#[test]
fn sprite_move_checks_native_slot_and_quantization_before_cb08() -> io::Result<()> {
    for (slot, quantum, expected) in [(0, 1, Some("CB08")), (150, 1, None), (0, 0, None)] {
        let first = 0x5000_0000 | slot;
        let request = EngineRequest::Effect(EffectCommand {
            origin: origin(),
            command: command(
                0x6a,
                0,
                &[first, 1.0f32.to_bits(), 1.0f32.to_bits(), quantum],
            ),
        });
        let mut world = strict_world();
        let result = world.execute(&mut OwnerAssets::default(), request);
        match expected {
            Some(finding_name) => assert_eq!(finding(&result.unwrap_err()), finding_name),
            None => {
                result?;
                assert!(world.script_sprites.is_pristine());
            }
        }
    }
    let mut words = vec![0, 0];
    words.extend(crate::common::command(
        0x6a,
        0,
        &[0x5000_0000, 1.0f32.to_bits(), 1.0f32.to_bits(), 1],
    ));
    words.extend(crate::common::command(0x00, 0, &[]));
    let mut session = crate::common::session_with(
        crate::common::evd(&words),
        crate::common::FactsAssets::default(),
        GameBuild::Debug,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..PlaybackPolicy::default()
        },
    )?;
    assert_eq!(finding(&session.run().unwrap_err()), "CB08");
    Ok(())
}

#[test]
fn camera_vibration_admits_both_selected_native_managers() -> io::Result<()> {
    let operands = [2, 0, 0, 0, 0, 0, 0, 0];
    let mut world = strict_world();
    world.execute(
        &mut OwnerAssets::default(),
        EngineRequest::Camera(CameraCommand {
            origin: origin(),
            command: command(0x57, 0, &operands),
        }),
    )?;
    for selection in [1, 2, 3] {
        world.execute(
            &mut OwnerAssets::default(),
            EngineRequest::Camera(CameraCommand {
                origin: origin(),
                command: command(0x57, selection, &operands),
            }),
        )?;
    }
    Ok(())
}

#[test]
fn unsupported_background_property_query_requires_a_node_hit() -> io::Result<()> {
    let request = EngineRequest::Background(BackgroundCommand {
        origin: origin(),
        command: command(0x4e, 8, &[1, u32::from_le_bytes(*b"Tree"), 0, 0, 0]),
    });
    for node in [Some(false), Some(true), None] {
        let mut world = strict_world();
        world.map.displayed = Some(4);
        let result = world.execute(
            &mut OwnerAssets {
                node,
                ..Default::default()
            },
            request.clone(),
        );
        match node {
            Some(false) => {
                result?;
            }
            Some(true) => assert_eq!(finding(&result.unwrap_err()), "CB09"),
            None => assert_eq!(finding(&result.unwrap_err()), "IN01"),
        }
    }
    Ok(())
}

#[test]
fn unowned_audio_selectors_stop_with_unknown_native_admission() {
    for (opcode, argument, operands) in [(0x7a, 0, vec![])] {
        let mut world = strict_world();
        let error = world
            .execute(
                &mut OwnerAssets::default(),
                EngineRequest::Audio(AudioCommand {
                    origin: origin(),
                    command: command(opcode, argument, &operands),
                }),
            )
            .unwrap_err();
        assert_eq!(finding(&error), "IN01");
    }
}

#[test]
fn recovered_voice_residency_settings_selectors_keep_native_bank_ownership() -> io::Result<()> {
    let mut world = strict_world();
    for selector in [0, 8, 10, 30] {
        world.execute(
            &mut OwnerAssets::default(),
            EngineRequest::Audio(AudioCommand {
                origin: origin(),
                command: command(0x74, selector, &[4]),
            }),
        )?;
    }
    assert_eq!(world.audio.bank_loads, 0);
    for selector in 1..=7 {
        let request = EngineRequest::Audio(AudioCommand {
            origin: origin(),
            command: command(0x74, selector, &[u32::from(selector) + 10]),
        });
        world.execute(&mut OwnerAssets::default(), request.clone())?;
        world.execute(&mut OwnerAssets::default(), request)?;
        assert_eq!(
            world.audio.battle_bank_aliases[usize::from(selector - 1)],
            Some(u32::from(selector) + 10)
        );
    }
    assert_eq!(world.audio.bank_loads, 7, "resident aliases do not reload");
    assert_eq!(
        world.audio.event_bank_alias, None,
        "battle banks do not replace event bank9"
    );
    world.execute(
        &mut OwnerAssets::default(),
        EngineRequest::Audio(AudioCommand {
            origin: origin(),
            command: command(0x74, 9, &[99]),
        }),
    )?;
    assert_eq!(world.audio.event_bank_alias, Some(99));
    Ok(())
}

#[test]
fn default_sound_name_without_calling_context_is_unknown_on_a_live_map() -> io::Result<()> {
    let request = EngineRequest::Audio(AudioCommand {
        origin: origin(),
        command: command(0x75, 0x84, &[0, 24, 0]),
    });
    let mut world = strict_world();
    world.execute(&mut OwnerAssets::default(), request.clone())?;
    world.map.displayed = Some(4);
    assert_eq!(
        finding(
            &world
                .execute(&mut OwnerAssets::default(), request)
                .unwrap_err()
        ),
        "IN01"
    );
    Ok(())
}
