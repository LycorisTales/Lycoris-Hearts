use lycoris_engine::{
    commands::flow,
    condition::{ConditionContext, check_condition},
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
    rng::EngineRandom,
};

#[test]
fn the_event_value_rng_is_not_the_legacy_lcg() -> std::io::Result<()> {
    let mut engine = EngineRandom::from_seed(0);
    let mut lcg = 0u32;
    let engine_draws: Vec<u32> = (0..16).map(|_| engine.next_event_value()).collect();
    let lcg_draws: Vec<u32> = (0..16)
        .map(|_| {
            lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            lcg & 0x7fff_ffff
        })
        .collect();
    assert_ne!(engine_draws, lcg_draws);
    Ok(())
}

#[test]
fn stop_script_reads_its_operands_the_engine_way() -> std::io::Result<()> {
    let command = lycoris_engine::commands::DecodedCommand {
        offset: 0,
        header: 0x0001_030b,
        opcode: 0x0b,
        argument: 0x01,
        operand_count: 3,
        keep_going: false,
        operands: vec![0x0400_0063, 0x1111_1111, 0x2222_2222],
    };
    let decoded = flow::command_0b(&command)?;
    assert_eq!(decoded.condition_id, 0x04);
    assert_eq!(decoded.script, 0x63);
    // Mode 1: the character word is not read even with argument bit 4 set.
    assert_eq!(decoded.character_word, None);
    Ok(())
}

#[test]
fn an_unported_base_answers_with_the_invert_flag() -> std::io::Result<()> {
    let flags = EventFlags::from_words([0; 256]);
    let mut values = EventValues { global: [0; 256] };
    let slot = ScriptValues {
        local: [0; 10],
        mode: 0,
    };
    let mut random = || 0u32;
    let mut context = ConditionContext {
        flags: &flags,
        values: &mut values,
        slot: Some(&slot),
        random: &mut random,
    };
    let plain = check_condition(0x06, 0, &mut context);
    assert!(!plain.result);
    assert!(plain.diagnostic.is_some());
    let inverted = check_condition(0x86, 0, &mut context);
    assert!(
        inverted.result,
        "the engine answers 1 for an inverted no-op base"
    );
    assert!(inverted.diagnostic.is_some());
    Ok(())
}
