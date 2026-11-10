use super::*;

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
fn words(presentation: &BattlePresentation) -> Vec<u32> {
    let mut words = Vec::new();
    presentation.fold_digest(&mut |word| words.push(word));
    words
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
fn battle_in_fan_follows_calc_fan_ee_order_and_rounds_every_vertex() {
    use crate::fall_control::ee;
    let frame = BattleInFrame {
        id: 0,
        sequence: 0,
        capture_pending: false,
        state: 0,
        capture_size: [640, 448],
        display_size: [640, 448],
        center: [10.25, -3.75],
        uv_center: [0.5, 0.5],
        rotation: 0.3,
        zoom: 1.0,
        fan_scale: 1.5,
        capture_scale: 1.0,
        center_alpha: 128,
        edge_alpha: 0,
        clut_low: 0,
        clut_high: 128,
        previous_color: 0,
        plane_color: 0,
        restore_scene: false,
    };
    let vertices = frame.fan_vertices();
    // MakeTag 27E630..27E648: the centre is cvt.w.s(0.5 + (cvt(0x800 - 320)
    // + 10.25)) too: 1738 - 1728 = 10, and 1820 - 1824 = -4.
    assert_eq!(vertices[0].position, [10.0, -4.0]);
    // Vertex 1, angle 0: adda.s/madd.s with precious_cosf(0), sqrt.s of the
    // integer 640*640 + 448*448 times 1.5.
    let radius = ee::mul(ee::sqrt(ee::cvt_s_w(640 * 640 + 448 * 448)), 1.5);
    let [cosine, sine] = crate::head_look::precious_sincos(0.0).unwrap();
    let x = ee::cvt_w_s(ee::add(
        0.5,
        ee::add(ee::add(1728.0, 10.25), ee::mul(cosine, radius)),
    ));
    let y = ee::cvt_w_s(ee::add(
        0.5,
        ee::add(ee::add(1824.0, -3.75), ee::mul(sine, radius)),
    ));
    assert_eq!(vertices[1].position, [(x - 1728) as f32, (y - 1824) as f32]);
    let uv_radius = ee::div(ee::div(radius, 448.0), 1.5);
    let [uv_cosine, _] = crate::head_look::precious_sincos(0.3).unwrap();
    assert_eq!(
        vertices[1].uv[0].to_bits(),
        ee::add(0.5, ee::mul(uv_cosine, uv_radius)).to_bits()
    );
}
