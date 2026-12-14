use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::CreateOutcome,
    condition::{BaseResult, Comparator},
    defaults::ScriptDefaults,
    event_values::ScriptValues,
    interpreter::{ConditionSlots, ScriptHost, ScriptSlot},
    placement::Vector3,
    script::Cursor,
    wait::TRIGGER_SLOTS,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::io;

struct NoAssets;
impl EventAssets for NoAssets {}

#[test]
fn world_host_exposes_policy_without_claiming_to_own_unknown_state() {
    for alternate in [false, true] {
        let mut world = World::new(
            GameBuild::Usa,
            PlaybackPolicy {
                unowned_condition_handler_result: alternate,
                unresolved_host_triggers_hold: alternate,
                ..PlaybackPolicy::default()
            },
        );
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.unowned_condition_handler_result(), alternate);
        assert_eq!(host.unresolved_host_triggers_hold(), alternate);
        assert!(
            host.condition_base(0x10, 0x0035_0000, 0, &ConditionSlots::new(&[], 0))
                .is_none()
        );

        assert_eq!(
            host.check_trigger(lycoris_engine::wait::TriggerRecord {
                kind: 11,
                ..lycoris_engine::wait::TriggerRecord::default()
            }),
            Some(false)
        );
        assert!(
            host.check_trigger(lycoris_engine::wait::TriggerRecord {
                kind: 13,
                ..lycoris_engine::wait::TriggerRecord::default()
            })
            .is_none()
        );
    }
    for name in [
        "unowned_condition_handler_result",
        "unowned_loading_bits_hold",
        "unresolved_host_triggers_hold",
    ] {
        assert!(PlaybackPolicy::knobs().iter().any(|knob| {
            knob.name == name && !knob.reason.is_empty() && knob.default.starts_with("false")
        }));
    }
}

/// One script slot block, as the interpreter would leave it for a live script.
fn slot(index: usize, mode: u8, script: u32, character: u16, variant: u16) -> ScriptSlot {
    ScriptSlot {
        invocation: std::sync::Arc::new(()),
        pause_mask: 0,
        schedule_percent: 0.0,
        index,
        defaults: ScriptDefaults {
            status: (mode & 0x0f) | 0x40,
            character,
            variant,
            object_name: [0; 16],
        },
        values: ScriptValues {
            local: [0; 10],
            mode: 0,
        },
        script_number: script,
        payload: None,
        cursor: Cursor(None),
        word_2c: 0,
        last_signal: None,
        triggers: [None; TRIGGER_SLOTS],
        float_slot: [0; 4],
        angle_slot: [0; 4],
    }
}

fn ask(
    world: &mut World,
    assets: &mut dyn EventAssets,
    base: u8,
    word0: u32,
    word1: u32,
) -> Option<BaseResult> {
    ask_with_slots(world, assets, base, word0, word1, &[], 0)
}

fn ask_with_slots(
    world: &mut World,
    assets: &mut dyn EventAssets,
    base: u8,
    word0: u32,
    word1: u32,
    slots: &[ScriptSlot],
    caller: usize,
) -> Option<BaseResult> {
    let view = ConditionSlots::new(slots, caller);
    let mut host = WorldHost { world, assets };
    host.condition_base(base, word0, word1, &view)
}

fn answered(result: Option<BaseResult>) -> io::Result<bool> {
    let result = result.ok_or_else(|| io::Error::other("the session did not answer this base"))?;
    assert_eq!(
        result.control & 0x80,
        0,
        "this base is a predicate: control bit 7 must stay clear"
    );
    Ok(result.ret != 0)
}

#[test]
fn base_0x0a_answers_the_slot_search_arm() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    // Slot 0 is the caller; slot 1 runs script 298 in mode 1 for 1061/0.
    let slots = [
        slot(0, 1, 298, 1061, 0),
        slot(1, 1, 298, 1061, 0),
        slot(2, 3, 400, 7, 0),
    ];
    let mut walk = |word0: u32, word1: u32, caller: usize| -> io::Result<bool> {
        answered(ask_with_slots(
            &mut world,
            &mut assets,
            0x0a,
            word0,
            word1,
            &slots,
            caller,
        ))
    };
    // byte 7 = 0x00: no mode (the -1 wildcard), no character pair, slot walk.
    assert!(walk(0, 298, 0)?);

    assert!(walk(0, 298, 1)?);
    // Nobody runs 299.
    assert!(!walk(0, 299, 0)?);
    // byte 7 = 0x80: the mode comes from byte 3. Mode 3 runs only script 400.
    assert!(!walk(0x0300_0000, 0x8000_0000 | 298, 0)?);
    assert!(walk(0x0300_0000, 0x8000_0000 | 400, 0)?);
    assert!(!walk(0x0100_0000, 0x8000_0000 | 400, 0)?);
    // byte 7 = 0x40: the character pair joins the search. 1061/0 runs 298;
    // 7/0 runs 400, and asking it for 298 finds nothing.
    assert!(walk(0x0000_0425, 0x4000_0000 | 298, 0)?);
    assert!(!walk(0x0000_0007, 0x4000_0000 | 298, 0)?);
    assert!(walk(0x0000_0007, 0x4000_0000 | 400, 0)?);
    Ok(())
}

#[test]
fn base_0x08_answers_the_entity_bands() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut band = |selector: u32, number: u32| -> io::Result<bool> {
        answered(ask(
            &mut world,
            &mut assets,
            0x08,
            (selector << 24) | number,
            0,
        ))
    };
    // 2: `n != 0 && n < 305`.
    assert!(band(2, 304)?);
    assert!(!band(2, 305)?);
    // 3: `1001 <= n < 1177`.
    assert!(band(3, 1001)?);
    assert!(!band(3, 1177)?);
    // 4: `2001 <= n < 2251`.
    assert!(band(4, 2250)?);
    assert!(!band(4, 2000)?);
    // 5: `3001 <= n < 3187`.
    assert!(band(5, 3186)?);
    assert!(!band(5, 3187)?);
    // 6: `4001 <= n < 4300`.
    assert!(band(6, 4299)?);
    assert!(!band(6, 4300)?);
    // A selector of 8 or more never reaches the jump table.
    assert!(!band(8, 1)?);
    assert!(!band(255, 1)?);
    Ok(())
}

#[test]
fn base_0x06_answers_a_character_to_character_distance() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;

    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x06,
        0x0100_0425,
        0x0064_0004
    ))?);
    for (number, position) in [
        (1061u32, Vector3::new(0.0, 0.0, 0.0)),
        (1, Vector3::new(30.0, 40.0, 0.0)),
    ] {
        assert!(matches!(
            world.actors.create(number, 0, None, 0)?,
            CreateOutcome::Created(_)
        ));
        let id = world
            .actors
            .find(number, 0)
            .ok_or_else(|| io::Error::other("no actor"))?;
        world
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("no actor"))?
            .placement
            .position = position;
    }
    // Subject 1061 (0x425) variant 0; target id 1 lives in operand bits 24-39,
    // i.e. byte 3 = 0x01 and byte 4 = 0x00; threshold is (word1 >> 16) & 0x3FFF.
    let word0 = 0x0100_0425;
    // The separation is exactly 50; 49 misses, 50 lands (`c.le.s`).
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        49 << 16
    ))?);
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        50 << 16
    ))?);
    // byte 7 bit 7 drops the y lane, leaving a separation of 30.
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        0x8000_0000 | (30 << 16)
    ))?);
    assert!(!answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        0x8000_0000 | (29 << 16)
    ))?);
    // Each small square vanishes when added separately to 100 squared.
    let id = world
        .actors
        .find(1, 0)
        .ok_or_else(|| io::Error::other("no target"))?;
    world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("no target"))?
        .placement
        .position = Vector3::new(100., 0.01953125, 0.01953125);
    assert!(answered(ask(
        &mut world,
        &mut assets,
        0x06,
        word0,
        100 << 16
    ))?);
    // byte 7 bit 6 makes the far end a stand position, which is reported.
    assert!(
        ask(
            &mut world,
            &mut assets,
            0x06,
            word0,
            0x4000_0000 | (50 << 16)
        )
        .is_none()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Base 0x04 — the world clock
// ---------------------------------------------------------------------------

#[test]
fn base_0x04_answers_the_world_clock_in_ticks() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    // `1 - Map6`'s live counter: day 1, 15:31:53.00.
    world.map.world_clock.counters = [8_538_780, 216_000];
    // byte 0 = 0x1F: counter selector 1 (the first world-clock counter) and all
    // four parts, so `left` is the whole counter back again.
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_001f, 8_538_780)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.control & 0x80, 0x80, "0x04 packs a comparison");
    assert_eq!(result.left, 8_538_780);
    assert_eq!(result.right, 8_538_780);
    assert_eq!(
        Comparator::from_selector(result.control & 7),
        Comparator::Equal
    );
    // byte 0 = 0x14: the hour only, 15 * 216000.
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_0014, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 15 * 216_000);
    // byte 0 = 0x16: hour and minute, 15:31.
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_0016, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 15 * 216_000 + 31 * 3_600);
    // Selector 2 is the second counter; selector 0 follows bit 29.
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_002f, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 216_000);
    world.map.world_clock.selected = 1;
    let result = ask(&mut world, &mut assets, 0x04, 0x0000_000f, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 216_000, "selector 0 follows config bit 29");

    let result = ask(&mut world, &mut assets, 0x04, 0x0000_003f, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.left, 0);
    // The comparator and the event-value bit still come from byte 3.
    let result = ask(&mut world, &mut assets, 0x04, 0xc000_001f, 0)
        .ok_or_else(|| io::Error::other("base 0x04 was not answered"))?;
    assert_eq!(result.control & 0x10, 0x10, "byte 3 bit 7 -> control bit 4");
    assert_eq!(
        Comparator::from_selector(result.control & 7),
        Comparator::GreaterOrEqual
    );
    // The answer is never treated as a hardware reading: the session reports the
    // counter as an input.
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.condition.world_clock_is_session_input")
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Condition forms whose required state is absent
// ---------------------------------------------------------------------------

#[test]
fn field_status_conditions_require_personal_state_before_life_reads() {
    use lycoris_engine::accuracy::AccuracyPolicy;

    // Condition 07 passes getter mode 1 with t0=0. Outside ready task 4, the
    // HP/max/ailment getters read the stored personal life pointer. An absent
    // manager would dereference null; it does not define a portable zero result.
    for code in [0u32, 1, 12] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        assert_eq!(world.policy.accuracy, AccuracyPolicy::Strict);
        assert!(world.session_seed.is_none());
        let mut assets = NoAssets;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert!(
            host.condition_base(7, (code << 16) | 7, 5, &ConditionSlots::new(&[], 0))
                .is_none(),
            "field code {code} requires personal data"
        );
        assert!(host.accuracy_fault().is_some());
        assert_eq!(host.world.stats().condition_bases_answered, 0);
    }

    // The unsigned number>=305 gate precedes the personal pointer. Code 12
    // stores are also inert before any life read and retain t0.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    for code in [0u32, 1, 12] {
        assert_eq!(
            host.condition_base(7, (code << 16) | 305, 5, &ConditionSlots::new(&[], 0)),
            Some(BaseResult::compared(0x80, 0, 5)),
            "field code {code} skips excluded personal numbers"
        );
    }
    assert_eq!(host.character_parameter(7, 0, 12, Some(99)), Some(99));
    assert!(host.accuracy_fault().is_none());
    assert!(host.world.session_seed.is_none());
}

#[test]
fn base_0x03_answers_the_pad() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;

    let idle = ask(&mut world, &mut assets, 0x03, 0x0002_00f0, 0)
        .ok_or_else(|| io::Error::other("base 0x03 is owned"))?;
    assert_eq!(idle.ret, 0, "no button, no direction");
    assert_eq!(idle.control & 0x80, 0, "a predicate never sets bit 7");
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.condition.pad_is_session_input")
    );
    // One queued session input is one Run's worth of held-and-edge bits.
    world.push_window_input(lycoris_engine::message::WindowInput::Down);
    world.set_tick(world.tick() + 1);
    let pressed = ask(&mut world, &mut assets, 0x03, 0x0002_00f0, 0)
        .ok_or_else(|| io::Error::other("base 0x03 is owned"))?;
    assert_eq!(pressed.ret, 1, "down is a direction on the edge word");

    world.set_tick(world.tick() + 1);
    let after = ask(&mut world, &mut assets, 0x03, 0x0002_00f0, 0)
        .ok_or_else(|| io::Error::other("base 0x03 is owned"))?;
    assert_eq!(after.ret, 0);
    assert_eq!(world.pad.inputs, 1);
    assert_eq!(world.pad.policy_presses, 0);
    assert_eq!(world.pad.answered, 3);
    Ok(())
}

#[test]
fn strict_null_actor_condition_branches_do_not_require_unreached_assets() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    let slots = ConditionSlots::new(&[], 0);
    let distance = host.condition_base(6, 7, 0x4000_0000, &slots).unwrap();
    assert_eq!(distance.ret, 0, "null subject precedes the stand operand");
    assert!(host.accuracy_fault().is_none());
    let height = host.condition_base(0x12, 7, 5, &slots).unwrap();
    assert_eq!(height.left, 0);
    assert_eq!(height.right, 5);
    assert!(
        host.accuracy_fault().is_none(),
        "null subject precedes landscape access"
    );
}
