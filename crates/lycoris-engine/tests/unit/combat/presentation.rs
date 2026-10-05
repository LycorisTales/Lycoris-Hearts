use super::*;

fn actor(index: u16) -> crate::actors::ActorId {
    crate::actors::ActorId {
        index,
        generation: 1,
    }
}
fn layout(count: usize) -> Arc<Paf> {
    let primitives = (0..count)
        .map(|index| paf::Primitive {
            masked_word: 0x8000_0000,
            masked_word_written: true,
            attribute_mask: 0x8000_0000,
            position: Some([index as i16 * 12, 3]),
            size: Some([20, 32]),
            source_uv: Some([0, 0]),
            scale: Some([1.0, 1.0]),
            colours: Some([0x8080_8080; 4]),
            ..paf::Primitive::default()
        })
        .collect();
    let mut source = paf::Sequence {
        clock: 0.0,
        offset: [0; 2],
        primitives,
        scratch_records: 0,
    }
    .snapshot();
    source.duration = 120;
    source.attribute = 0xC000;
    Arc::new(source)
}
fn animation(duration: u16) -> Arc<Paf> {
    let mut source = (*layout(0)).clone();
    source.duration = duration;
    source.attribute = 0;
    source.blocks.clear();
    Arc::new(source)
}
fn words(presentation: &BattlePresentation) -> Vec<u32> {
    let mut words = Vec::new();
    presentation.fold_digest(&mut |word| words.push(word));
    words
}
fn frame_primitives(frame: &BattlePrimitiveFrame) -> Vec<paf::Primitive> {
    frame.pose.evaluate(0.0, [0; 2]).primitives
}

#[test]
fn camp_layout_alias_offsets_apply_before_hud_status_and_volty_entry_tracks() {
    let hud = HeroHud::new_at(layout(17), 0.0, [-17, 5]);
    assert_eq!(hud.window.primitives()[2].position, Some([7, 8]));
    let icon = BattleStatusIcon::new_at(actor(0), 0, 0xA2, layout(7), animation(2), 0.0, [-17, 5])
        .unwrap();
    assert_eq!(icon.window.primitives()[2].position, Some([7, 8]));
    let damage = BattleVoltyDamage::new_at(
        BattleVoltyParameter {
            amount: 10,
            style: 0,
        },
        layout(9),
        animation(2),
        0.0,
        [-17, 5],
    )
    .unwrap();
    assert_eq!(damage.window.primitives()[2].position, Some([7, 8]));
}

#[test]
fn camp_sprite_constructor_hidden_seed_survives_partial_layout_masks() {
    let mut source = (*layout(3)).clone();
    for (record, (value, mask)) in source.blocks[0].records.iter_mut().zip([
        (0x5800_0000u32, 0x5800_0000u32),
        (0, 0x8000_0000),
        (0x8000_0000, 0x8000_0000),
    ]) {
        let command = &mut record.commands[0];
        assert_eq!(command.field, paf::Field::MaskedWord);
        command.operand = [value, mask]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
    }
    for wide in [false, true] {
        let window = BattlePafWindow::from_sequence_at_wide(
            0x44,
            Arc::new(source.clone()),
            0.0,
            [0; 2],
            wide,
        );
        for primitives in [
            window.primitives().to_vec(),
            window.pose().evaluate(0.0, [0; 2]).primitives,
        ] {
            assert_ne!(primitives[0].attribute(0) & 0x8000_0000, 0);
            assert_eq!(primitives[1].attribute(0) & 0x8000_0000, 0);
            assert_ne!(primitives[2].attribute(0) & 0x8000_0000, 0);
        }
    }
}

#[test]
fn camp_wide_primitive_seed_precedes_the_first_authored_attribute_mask() {
    let mut source = (*layout(2)).clone();
    // The first layout record explicitly clears wide on object1. Object0
    // retains Setup's seed because its source mask only controls visibility.
    let command = &mut source.blocks[0].records[1].commands[0];
    assert_eq!(command.field, paf::Field::MaskedWord);
    command.operand = [0x8000_0000u32, 0x8800_0000]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let source = Arc::new(source);
    let wide = BattlePafWindow::from_sequence_at_wide(0x50, source.clone(), 0.0, [0; 2], true);
    assert_ne!(wide.primitives()[0].attribute(0) & 0x0800_0000, 0);
    assert_eq!(wide.primitives()[1].attribute(0) & 0x0800_0000, 0);
    let published = wide.pose().evaluate(0.0, [0; 2]).primitives;
    assert_ne!(published[0].attribute(0) & 0x0800_0000, 0);
    assert_eq!(published[1].attribute(0) & 0x0800_0000, 0);
    let ordinary = BattlePafWindow::from_sequence_at(0x50, source, 0.0, [0; 2]);
    assert_eq!(ordinary.primitives()[0].attribute(0) & 0x0800_0000, 0);
}

#[test]
fn hud_status_and_volty_publish_the_native_initial_wide_primitive_flag() {
    let hud = HeroHud::new_at_wide(layout(17), 0.0, [0; 2], true);
    let icon = BattleStatusIcon::new_at_wide(
        actor(0),
        0,
        0xA2,
        layout(7),
        animation(2),
        0.0,
        [0; 2],
        true,
    )
    .unwrap();
    let damage = BattleVoltyDamage::new_at_wide(
        BattleVoltyParameter {
            amount: 10,
            style: 0,
        },
        layout(9),
        animation(2),
        0.0,
        [0; 2],
        true,
    )
    .unwrap();
    for window in [&hud.window, &icon.window, &damage.window] {
        assert!(
            window
                .primitives()
                .iter()
                .all(|primitive| { primitive.attribute(0) & 0x0800_0000 != 0 })
        );
    }
    assert!(
        frame_primitives(&damage.frame())
            .iter()
            .all(|primitive| primitive.attribute(0) & 0x0800_0000 != 0)
    );
}

#[test]
fn camp_source_offset_reset_preserves_existing_layout_until_future_records() {
    let source = layout(1);
    let mut window = BattlePafWindow::from_sequence_at(0xFA, source.clone(), 0.0, [-19, 4]);
    assert_eq!(window.primitives()[0].position, Some([-19, 7]));
    window.set_source_offset([0, 0]);
    assert_eq!(window.primitives()[0].position, Some([-19, 7]));
    let checkpoint = window.clone();
    window.play(0xFC, source.clone(), 0.0);
    assert_eq!(window.primitives()[0].position, Some([0, 3]));
    let mut replay = checkpoint;
    replay.play(0xFC, source, 0.0);
    assert_eq!(window, replay);
}

#[test]
fn hero_warning_reset_uses_colours_captured_after_entry_update() {
    let mut hud = HeroHud::new(layout(17), 0.0);
    let source_color = [0x1020_3040; 4];
    hud.window.primitive_mut(1).unwrap().colours = Some(source_color);
    hud.window.primitive_mut(5).unwrap().colours = Some(source_color);
    hud.capture_original_colors();
    let low = HeroHudData {
        hp: 1,
        hp_max: 100,
        volty: 100,
    };
    hud.update(Some(low));
    hud.window.primitive_mut(1).unwrap().colours = Some([0; 4]);
    hud.window.primitive_mut(5).unwrap().colours = Some([0; 4]);
    hud.update(Some(HeroHudData { hp: 100, ..low }));
    assert_eq!(hud.window.primitives()[1].colours, Some(source_color));
    assert_eq!(hud.window.primitives()[5].colours, Some(source_color));
}

#[test]
fn hud_manager_preserves_trails_across_window_recreation_and_absent_hero() {
    let mut meters = HeroHudMeters::default();
    meters.update(Some(HeroHudData {
        hp: 100,
        hp_max: 100,
        volty: 80,
    }));
    let mut hud = HeroHud::new(layout(17), 1.0);
    hud.copy_meters(meters);
    let data = Some(HeroHudData {
        hp: 20,
        hp_max: 100,
        volty: 5,
    });
    let changes = meters.update(data);
    assert_eq!(
        hud.apply_meter_update(meters, data, changes),
        [
            HeroHudAnimation::Play(0x56),
            HeroHudAnimation::Play(0xF2),
            HeroHudAnimation::Play(0x58),
            HeroHudAnimation::Play(0xE2)
        ]
    );
    assert_eq!((meters.hp_before, meters.volty_before), (100, 80));
    assert_eq!(meters.update(data), HeroHudChanges::default());
    let mut reopened = HeroHud::new(layout(17), 1.0);
    reopened.copy_meters(meters);
    assert_eq!((reopened.hp_before, reopened.volty_before), (100, 80));
    assert!(meters.update(None).hp_damage);
    assert_eq!(
        (meters.hp, meters.hp_before, meters.hp_max, meters.volty),
        (0, 20, 100, 5)
    );
    assert!(!meters.update(None).hp_damage);
}

#[test]
fn gauges_cache_the_first_nonzero_width_and_survive_authored_width_changes() {
    let mut hud = HeroHud::new(layout(17), 1.0);
    hud.hp_max = 100;
    hud.hp = 0;
    hud.volty = 0;
    hud.hp_before = 0;
    hud.volty_before = 0;
    hud.update_gauge_widths().unwrap();
    assert_eq!(hud.gauge_widths, [Some(20); 4]);
    assert!((5..9).all(|index| hud.window.primitives()[index].hidden(0)));
    hud.hp = 50;
    hud.volty_before = 20;
    hud.update_gauge_widths().unwrap();
    assert_eq!(hud.gauge_widths, [Some(20); 4]);
    assert_eq!(hud.window.primitives()[5].size, Some([10, 32]));
    assert_eq!(hud.window.primitives()[8].size, Some([4, 32]));
    assert!(!hud.window.primitives()[5].hidden(0));
    assert!(!hud.window.primitives()[8].hidden(0));
    hud.window.primitive_mut(5).unwrap().size = Some([8, 32]);
    hud.window.primitive_mut(8).unwrap().size = Some([3, 32]);
    hud.update_gauge_widths().unwrap();
    assert_eq!(hud.gauge_widths, [Some(20); 4]);
    assert_eq!(hud.window.primitives()[5].size, Some([10, 32]));
    assert_eq!(hud.window.primitives()[8].size, Some([4, 32]));
}

#[test]
fn hero_gauge_zero_width_waits_for_source_size_then_updates_and_replays() {
    let mut hud = HeroHud::new(layout(17), 1.0);
    hud.hp_max = 3;
    hud.hp = 1;
    hud.window.primitive_mut(5).unwrap().size = Some([0, 32]);
    hud.update_gauge_widths().unwrap();
    assert_eq!(hud.gauge_widths[0], Some(0));
    assert!(hud.window.primitives()[5].hidden(0));
    hud.window.primitive_mut(5).unwrap().size = Some([280, 32]);
    let mut checkpoint = hud.clone();
    for state in [&mut hud, &mut checkpoint] {
        state.update_gauge_widths().unwrap();
        assert_eq!(state.gauge_widths[0], Some(280));
        assert_eq!(state.window.primitives()[5].size, Some([93, 32]));
        assert!(!state.window.primitives()[5].hidden(0));
        state.hp = 0;
        state.update_gauge_widths().unwrap();
        assert!(state.window.primitives()[5].hidden(0));
        assert_eq!(state.window.primitives()[5].size, Some([93, 32]));
    }
    let mut original = Vec::new();
    let mut restored = Vec::new();
    hud.fold_digest(&mut |word| original.push(word));
    checkpoint.fold_digest(&mut |word| restored.push(word));
    assert_eq!(original, restored);
    assert!(hud.frame().unwrap().pose.evaluate(0.0, [0; 2]).primitives[5].hidden(0));
}

#[derive(Default)]
struct ColourEvidence {
    working: bool,
    commands: Vec<BattleColourCommand>,
}
impl BattleColourHost for ColourEvidence {
    fn play(&mut self, command: BattleColourCommand) -> io::Result<()> {
        self.commands.push(command);
        self.working = true;
        Ok(())
    }
    fn working(&mut self) -> io::Result<bool> {
        Ok(self.working)
    }
}

#[test]
fn death_waits_for_actual_auto_rate_completion_and_preempts_then_restarts_damage() {
    let mut controller = BattleColourController::default();
    let mut host = ColourEvidence::default();
    controller.start(1).unwrap();
    controller.run(1.0, &mut host).unwrap();
    assert_eq!(
        host.commands,
        [BattleColourCommand::Colour {
            to: [2.0; 3],
            duration: 5.0
        }]
    );
    controller.start(0).unwrap();
    controller.run(1000.0, &mut host).unwrap();
    assert_eq!(controller.modes, [2, 1, 0]);
    assert!(controller.mode_working(0));
    assert_eq!(
        host.commands[1..],
        [
            BattleColourCommand::Transparent {
                from: None,
                to: 0.0,
                duration: 30.0
            },
            BattleColourCommand::Colour {
                to: [0.0; 3],
                duration: 30.0
            }
        ]
    );
    controller.run(1000.0, &mut host).unwrap();
    assert!(controller.mode_working(0));
    host.working = false;
    controller.run(0.0, &mut host).unwrap();
    assert_eq!(controller.modes, [0, 1, 0]);
    controller.run(0.0, &mut host).unwrap();
    assert_eq!(controller.modes, [0, 2, 0]);
    assert_eq!(
        host.commands.last(),
        Some(&BattleColourCommand::Colour {
            to: [2.0; 3],
            duration: 5.0
        })
    );
}

#[test]
fn revive_uses_explicit_zero_alpha_and_damage_flash_retains_4_2_4_waits() {
    let mut controller = BattleColourController::default();
    let mut host = ColourEvidence::default();
    controller.start(2).unwrap();
    controller.run(1.0, &mut host).unwrap();
    assert_eq!(
        host.commands,
        [BattleColourCommand::Transparent {
            from: Some(0.0),
            to: 1.0,
            duration: 30.0
        }]
    );
    host.working = false;
    controller.run(0.0, &mut host).unwrap();
    assert!(!controller.mode_working(2));
    controller.start(1).unwrap();
    controller.run(0.0, &mut host).unwrap();
    for (wait, target) in [(4.0, 1.0), (2.0, 2.0), (4.0, 1.0)] {
        host.working = false;
        controller.run(0.0, &mut host).unwrap();
        assert_eq!(controller.timer, wait);
        controller.run(wait - 0.5, &mut host).unwrap();
        let count = host.commands.len();
        controller.run(0.5, &mut host).unwrap();
        assert_eq!(host.commands.len(), count + 1);
        assert_eq!(
            host.commands.last(),
            Some(&BattleColourCommand::Colour {
                to: [target; 3],
                duration: 5.0
            })
        );
    }
    host.working = false;
    controller.run(0.0, &mut host).unwrap();
    assert!(!controller.mode_working(1));
}

#[test]
fn fence_animation_samples_before_message_expiry_and_repeat_out_does_not_restart() {
    let mut fence = ConversationFence::default();
    fence.request_in();
    fence.window = Some(BattlePafWindow::new(layout(1), 0.0));
    fence.request_out(5.0);
    fence.run_primitives(2.5);
    assert_eq!(
        fence.window.as_ref().unwrap().primitives()[0]
            .colours
            .unwrap()[0]
            >> 24,
        128
    );
    fence.run_window(2.5);
    fence.request_out(5.0);
    assert_eq!(fence.remaining, Some(2.5));
    fence.run_primitives(2.5);
    assert_eq!(
        fence.window.as_ref().unwrap().primitives()[0]
            .colours
            .unwrap()[0]
            >> 24,
        64
    );
    fence.run_window(2.5);
    assert!(fence.window.is_none());
    assert!(!fence.requested);
    fence.request_in();
    fence.request_out(0.0);
    assert!(!fence.requested);
}

#[test]
fn finite_damage_capture_holds_last_point_and_numeric_art_uses_native_pairs() {
    let request = BattleDamageRequest {
        actor: actor(1),
        value: 42,
        style: 3,
        delay: 0.0,
        capture_time: 1.0,
    };
    let mut number = BattleDamageNumber::new(request, layout(8), 0.0).unwrap();
    assert_eq!(number.center_offset, 60.0);
    let primitives = number.window.primitives();
    assert_eq!(primitives[2].source_uv, Some([80, 0]));
    assert_eq!(primitives[0].source_uv, Some([40, 0]));
    assert_eq!(primitives[0].colours.unwrap()[0], 0x8030_A28A);
    assert_eq!(primitives[1].colours.unwrap()[0], 0x8080_8080);
    assert_ne!(primitives[4].masked_word & 0x8000_0000, 0);
    number.capture(Some([10.0, 20.0, 30.0]), 1.0);
    number.capture(Some([40.0, 50.0, 60.0]), 1.0);
    assert_eq!(number.captured, [10.0, -30.0, 30.0]);
    number.project([80.0, 10.0, 101.0], true);
    assert!(number.visible);
    assert_eq!(number.window.primitives()[0].position, Some([20, 13]));
    number.project([80.0, 10.0, 100.0], true);
    assert!(!number.visible);
}

#[test]
fn status_set_type_preserves_constructor_type_and_wink_owns_visibility() {
    let mut icon = BattleStatusIcon::new(actor(2), 0, 0xA2, layout(6), animation(2), 0.0).unwrap();
    icon.set_type(4).unwrap();
    assert_eq!(icon.kind, 0);
    assert_eq!(icon.window.primitives()[5].masked_word & 0x8000_0000, 0);
    icon.project([20.0, 30.0, 101.0], true).unwrap();
    assert_eq!(icon.window.primitives()[1].masked_word & 0x8000_0000, 0);
    icon.wink(animation(2), 0.0);
    icon.show_object(0, false).unwrap();
    icon.project([20.0, 30.0, 101.0], true).unwrap();
    assert_ne!(icon.window.primitives()[1].masked_word & 0x8000_0000, 0);
    icon.set_type(1).unwrap();
    assert!(!icon.blinking);
    assert!(!icon.window.contains(0xA8));
}

#[test]
fn volty_sum_wraps_halfword_before_cap_and_glyphs_use_source_large_font() {
    let mut damage = BattleVoltyDamage::new(
        BattleVoltyParameter {
            amount: 9999,
            style: 0,
        },
        layout(9),
        animation(2),
        0.0,
    )
    .unwrap();
    damage.count_up(
        BattleVoltyParameter {
            amount: 60000,
            style: 5,
        },
        animation(3),
        0.0,
    );
    assert_eq!(damage.total, 4463);
    assert_eq!(damage.style, 2);
    let primitives = frame_primitives(&damage.frame());
    assert_eq!(primitives[0].source_uv, Some([120, 0]));
    assert_eq!(primitives[3].source_uv, Some([160, 0]));
    assert_eq!(primitives[4].texture_page, Some(0x0011_2418));
    assert_eq!(primitives[4].size, Some([40, 64]));
    assert_eq!(primitives[4].colours, Some([0x808C_8C8C; 4]));
    let original = damage.window.primitives()[4].source_uv;
    damage.frame();
    assert_eq!(damage.window.primitives()[4].source_uv, original);
    damage.total = 3;
    let primitives = frame_primitives(&damage.frame());
    assert_eq!(primitives[0].masked_word & 0x8000_0000, 0);
    assert_ne!(primitives[1].masked_word & 0x8000_0000, 0);
    assert!(
        BattleVoltyDamage::new(
            BattleVoltyParameter {
                amount: 1,
                style: 3
            },
            layout(9),
            animation(2),
            0.0
        )
        .is_err()
    );
}

#[test]
fn future_paf_content_and_hidden_presentation_state_are_checkpointed() {
    let mut presentation = BattlePresentation::default();
    let mut window = BattlePafWindow::new(layout(1), 0.0);
    let mut source = (*layout(1)).clone();
    source.blocks[0].timestamp = 10;
    window.play(3, Arc::new(source.clone()), 0.0);
    presentation.fence.window = Some(window);
    let saved = words(&presentation);
    assert_eq!(saved, words(&presentation.clone()));
    source.blocks[0].records[0].commands[0].operand[0] ^= 1;
    presentation.fence.window.as_mut().unwrap().tracks[1].source = Arc::new(source);
    assert_ne!(saved, words(&presentation));
    let before = words(&presentation);
    presentation.hud_meters.hp_before = 6;
    assert_ne!(before, words(&presentation));
}

#[test]
fn primitive_animation_continues_when_its_window_manager_is_stopped() {
    let mut presentation = BattlePresentation::default();
    let mut hud = HeroHud::new(layout(17), 0.0);
    hud.window.stop_all();
    hud.window.play(1, animation(2), 1.0);
    presentation.hud = Some(hud);
    presentation.windows.insert(
        8,
        BattleWindow {
            stopped: true,
            ..BattleWindow::default()
        },
    );
    presentation.run_primitives(1.0).unwrap();
    assert!(presentation.hud.as_ref().unwrap().window.contains(1));
    presentation.run_primitives(1.0).unwrap();
    assert!(presentation.hud.as_ref().unwrap().window.idle());
}

#[test]
fn capture_ack_is_generation_qualified_and_does_not_advance_time_or_rng() {
    let mut fade = BattleInFade::new(17, [640, 224]).unwrap();
    let mut random = EngineRandom::from_seed(42);
    let before = random.clone();
    for _ in 0..20 {
        assert!(
            fade.run(100.0, &mut random)
                .unwrap()
                .unwrap()
                .capture_pending
        );
    }
    assert_eq!(random, before);
    assert_eq!(fade.state(), 0);
    assert_eq!(fade.timer(), 0.0);
    assert_eq!(fade.working(), 5);
    fade.capture_ready(16);
    assert_eq!(fade.working(), 5);
    fade.capture_ready(17);
    assert_eq!(fade.working(), 1);
    let frame = fade.run(1.0, &mut random).unwrap().unwrap();
    let mut expected = before;
    expected.draw_float();
    expected.draw_float();
    assert_eq!(random, expected);
    assert_eq!(frame.state, 3);
    assert_eq!(fade.timer(), 14.0);
    assert_eq!(frame.sequence, 1);
}

#[test]
fn native_states_reach_indefinite_hold_then_release_to_live_scene_and_stop() {
    let mut fade = BattleInFade::new(1, [640, 224]).unwrap();
    let mut random = EngineRandom::from_seed(1);
    fade.capture_ready(1);
    fade.run(15.0, &mut random).unwrap();
    assert_eq!(fade.state(), 3);
    assert_eq!(fade.timer(), 0.0);
    let frame = fade.run(90.0, &mut random).unwrap().unwrap();
    assert_eq!(frame.state, 4);
    assert_eq!(frame.center_alpha, 64);
    assert_eq!(fade.timer(), 0.0);
    fade.run(1.0, &mut random).unwrap();
    assert_eq!(fade.state(), 5);
    let rng = random.clone();
    for _ in 0..20 {
        let frame = fade.run(1000.0, &mut random).unwrap().unwrap();
        assert_eq!(frame.state, 5);
        assert!(!frame.restore_scene);
        assert_eq!(frame.center_alpha, 27);
        assert_eq!(frame.clut_high, 190);
    }
    assert_eq!(random, rng);
    fade.release();
    let frame = fade.run(24.0, &mut random).unwrap().unwrap();
    assert_eq!(frame.state, 6);
    assert!(frame.restore_scene);
    assert_eq!(fade.timer(), 0.0);
    let frame = fade.run(15.0, &mut random).unwrap().unwrap();
    assert_eq!(frame.state, 7);
    assert_eq!(frame.fan_scale, 0.5);
    assert_eq!(frame.center_alpha, 56);
    assert_eq!(frame.edge_alpha, 8);
    let frame = fade.run(1.0, &mut random).unwrap().unwrap();
    assert_eq!(frame.state, 8);
    assert_eq!(frame.center_alpha, 128);
    assert_eq!(frame.edge_alpha, 128);
    assert!(fade.run(1.0, &mut random).unwrap().is_none());
    assert_eq!(fade.working(), 0);
}

#[test]
fn release_before_capture_is_latched_until_the_native_hold_state() {
    let mut fade = BattleInFade::new(3, [640, 448]).unwrap();
    let mut random = EngineRandom::from_seed(3);
    fade.release();
    fade.run(500.0, &mut random).unwrap();
    assert_eq!(fade.state(), 0);
    fade.capture_ready(3);
    fade.run(15.0, &mut random).unwrap();
    fade.run(90.0, &mut random).unwrap();
    fade.run(1.0, &mut random).unwrap();
    assert!(!fade.frame().unwrap().restore_scene);
    fade.run(1.0, &mut random).unwrap();
    assert!(fade.frame().unwrap().restore_scene);
}

#[test]
fn public_fade_entry_never_persists_the_timer_zero_state2_continuation() {
    for sync in [0.0, 0.25, 1.0, 15.0, 150.0] {
        let mut fade = BattleInFade::new(1, [640, 224]).unwrap();
        let mut random = EngineRandom::from_seed(17);
        fade.release();
        fade.capture_ready(1);
        let frame = fade.run(sync, &mut random).unwrap().unwrap();
        assert_eq!(frame.state, 3);
        for _ in 0..700 {
            match fade.run(sync, &mut random).unwrap() {
                Some(frame) => assert!(matches!(frame.state, 3..=8)),
                None => break,
            }
        }
    }
}

#[test]
fn drift_is_per_run_and_blur_approaches_the_hold_without_edge_alpha_wrap() {
    let mut a = BattleInFade::new(1, [640, 224]).unwrap();
    a.capture_ready(1);
    let mut random = EngineRandom::from_seed(8);
    a.run(0.0, &mut random).unwrap();
    let mut b = a.clone();
    let mut random_b = random.clone();
    let fa = a.run(0.0, &mut random).unwrap().unwrap();
    let fb = b.run(5.0, &mut random_b).unwrap().unwrap();
    assert_eq!(fa.uv_center, fb.uv_center);
    assert_ne!(fa.zoom, fb.zoom);
    assert_eq!(random, random_b);
    a.timer = 0.0;
    a.run(0.0, &mut random).unwrap();
    assert_eq!(a.state(), 4);
    // Source jump table3722D0 selects USA27B408 for state4. Its EE
    // constants are 64,-37 and 128,62; no store targets edge alpha+695.
    for (remaining, center, clut) in [(90.0, 64, 128), (45.0, 45, 159), (1.0, 27, 189)] {
        a.timer = remaining;
        let frame = a.run(0.0, &mut random).unwrap().unwrap();
        assert_eq!(
            (frame.center_alpha, frame.edge_alpha, frame.clut_high),
            (center, 0, clut)
        );
    }
    a.timer = 0.0;
    let final_ramp = a.run(0.0, &mut random).unwrap().unwrap();
    assert_eq!(final_ramp.state, 5);
    assert_eq!(
        (
            final_ramp.center_alpha,
            final_ramp.edge_alpha,
            final_ramp.clut_high
        ),
        (27, 0, 189)
    );
    let held = a.run(0.0, &mut random).unwrap().unwrap();
    assert_eq!(
        (held.center_alpha, held.edge_alpha, held.clut_high),
        (27, 0, 190)
    );
}

#[test]
fn fan_is_native_ten_segment_closed_ring_and_clut_is_black_alpha() {
    let fade = BattleInFade::new(1, [640, 224]).unwrap();
    let mut frame = fade.frame().unwrap();
    frame.center_alpha = 56;
    frame.edge_alpha = 8;
    let vertices = frame.fan_vertices();
    assert_eq!(vertices[0].position, [320.0, 112.0]);
    assert_eq!(vertices[0].alpha, 56);
    assert!(vertices[1..].iter().all(|vertex| vertex.alpha == 8));
    assert_eq!(vertices[1].position, vertices[11].position);
    assert!((vertices[1].uv[0] - vertices[11].uv[0]).abs() < 0.00001);
    frame.clut_low = 10;
    frame.clut_high = 110;
    assert_eq!(frame.clut_alpha(9), 0);
    assert_eq!(frame.clut_alpha(10), 10);
    assert_eq!(frame.clut_alpha(60), 74);
    assert_eq!(frame.clut_alpha(110), 128);
}

#[test]
fn cloning_preserves_release_capture_geometry_rng_order_and_digest() {
    let mut fade = BattleInFade::new(9, [640, 224]).unwrap();
    fade.capture_ready(9);
    let mut random = EngineRandom::from_seed(52);
    fade.run(1.0, &mut random).unwrap();
    fade.release();
    let mut cloned = fade.clone();
    let mut rng_clone = random.clone();
    for _ in 0..140 {
        assert_eq!(
            fade.run(1.0, &mut random).unwrap(),
            cloned.run(1.0, &mut rng_clone).unwrap()
        );
    }
    let mut digest_a = Vec::new();
    let mut digest_b = Vec::new();
    fade.fold_digest(&mut |word| digest_a.push(word));
    cloned.fold_digest(&mut |word| digest_b.push(word));
    assert_eq!(digest_a, digest_b);
    assert_eq!(random, rng_clone);
}

#[test]
fn native_miss_label_stops_after_one_authored_cycle_while_regular_tracks_can_loop()
-> std::io::Result<()> {
    // USA archive4 memberC: duration38, attribute4000. Damage SetData
    // supplies repeat count0; ordinary CCampWindow supplies -1.
    let source = std::sync::Arc::new(lycoris_formats::paf::Paf {
        offset: 0,
        attribute: 0x4000,
        unknown: 0,
        duration: 38,
        primitive_count: 2,
        last_block_words: 0,
        blocks: vec![],
        end: 0,
    });
    let mut miss = BattleDamageNumber::new(
        BattleDamageRequest {
            actor: crate::actors::ActorId {
                index: 1,
                generation: 1,
            },
            value: -1,
            style: 0,
            delay: 0.0,
            capture_time: -1.0,
        },
        source.clone(),
        1.0,
    )?;
    let mut looping = BattlePafWindow::from_sequence(0xC, source, 1.0);
    for _ in 0..36 {
        miss.window.run(1.0);
        looping.run(1.0);
    }
    assert!(!miss.window.idle());
    let checkpoint = miss.clone();
    for _ in 0..2 {
        miss.window.run(1.0);
        assert!(!miss.window.idle()); // terminal frame awaits its native sample
        miss.window.run(1.0);
        assert!(miss.window.idle());
        miss = checkpoint.clone();
    }
    for _ in 0..80 {
        looping.run(1.0);
    }
    assert!(!looping.idle());
    Ok(())
}

#[test]
fn volty_number_helpers_are_created_by_count_up_and_survive_checkpoint() {
    // Volty Init3F0290 does not call Update; CCampNumberObject323130 starts
    // with no glyph array. Refresh3223B4 returns while that array is absent.
    // This includes nonzero initial parameters: it is helper lifetime, not
    // a zero-value display rule or an invented opening-animation delay.
    for initial in [0, 4321] {
        let mut damage = BattleVoltyDamage::new(
            BattleVoltyParameter {
                amount: initial,
                style: 0,
            },
            layout(9),
            animation(9),
            1.0,
        )
        .unwrap();
        for _ in 0..30 {
            assert!(
                frame_primitives(&damage.frame())[..8]
                    .iter()
                    .all(|p| p.hidden(0))
            );
            damage.window.run(1.0);
        }
        let saved = damage.clone();
        let mut altered = saved.clone();
        altered.numbers_initialized = true;
        let (mut absent_digest, mut present_digest) = (Vec::new(), Vec::new());
        saved.fold_digest(&mut |word| absent_digest.push(word));
        altered.fold_digest(&mut |word| present_digest.push(word));
        assert_ne!(
            absent_digest, present_digest,
            "glyph allocation state is checkpointed"
        );
        let mut restored = saved;
        for live in [&mut damage, &mut restored] {
            live.count_up(
                BattleVoltyParameter {
                    amount: 0,
                    style: 2,
                },
                animation(101),
                1.0,
            );
            let posed = frame_primitives(&live.frame());
            assert!(!posed[0].hidden(0), "CountUp creates even a zero digit");
            assert!(!posed[4].hidden(0));
            assert!(!posed[8].hidden(0), "CountUp shows the authored streak");
            assert_eq!(
                posed[..8].iter().filter(|p| !p.hidden(0)).count(),
                if initial == 0 { 2 } else { 8 }
            );
        }
        assert_eq!(
            frame_primitives(&damage.frame()),
            frame_primitives(&restored.frame())
        );
    }
}
