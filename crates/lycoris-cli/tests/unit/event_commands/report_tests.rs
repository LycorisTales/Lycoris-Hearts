use super::*;

fn trace(opcode: u8, argument: u8, operands: &[u32]) -> TraceEntry {
    let info = table::info(opcode);
    TraceEntry {
        tick: 7,
        slot: 0,
        mode: 1,
        script: 2,
        offset: 12,
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands: operands.to_vec(),
        family: info.family.as_str(),
        name: info.name,
        status: info.route,
        result: 1,
    }
}

#[test]
fn report_keeps_route_form_and_consumer_outcome_independent() {
    // World has a consumer for the direct/camera listener form. An
    // interpreter-only trace still cannot witness its application.
    let listener = entry_json(&trace(0x79, 4, &[]));
    assert_eq!(listener["route"], "generic_world_owner");
    assert_eq!(listener["form_qualification"]["kind"], "unclassified");
    assert_eq!(listener["consumer_outcome"], "unobserved");

    // The speed-only setter has a live implementation. A static trace
    // still cannot prove a live actor was selected or a mutation applied.
    let setter = entry_json(&trace(0x24, 0, &[1, 0x3f80_0000]));
    assert_eq!(setter["route"], "generic_world_owner");
    assert_eq!(setter["form_qualification"]["kind"], "unclassified");
    assert!(setter["form_qualification"]["finding"].is_null());
    assert_eq!(setter["consumer_outcome"], "unobserved");

    // Flag 1 on 0x4C is a native no-store form despite the table route.
    let no_store = entry_json(&trace(0x4c, 0, &[1]));
    assert_eq!(no_store["route"], "generic_unowned");
    assert_eq!(no_store["form_qualification"]["kind"], "known_native_noop");
    assert_eq!(no_store["consumer_outcome"], "unobserved");

    // An actually unowned write form stays distinct from the no-op.
    let unowned_write = entry_json(&trace(0x4c, 0, &[4]));
    assert_eq!(unowned_write["route"], "generic_unowned");
    assert_eq!(unowned_write["form_qualification"]["finding"], "CB10c");
    assert_eq!(
        unowned_write["form_qualification"]["activation_proven"],
        false
    );
    assert_eq!(unowned_write["consumer_outcome"], "unobserved");
}
