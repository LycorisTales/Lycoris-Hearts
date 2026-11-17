use super::*;
use crate::commands::DecodedCommand;

fn command(opcode: u8, argument: u8, operands: Vec<u32>) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: u32::from(opcode) | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands,
    }
}

#[test]
fn command_47_keeps_overlapping_writes_in_stream_order() -> io::Result<()> {
    let mut state = BackgroundVisibility::default();
    let broad = command(0x47, 0x43, vec![u32::from_le_bytes(*b"EVA_")]);
    let narrow = command(0x47, 0x42, vec![u32::from_le_bytes(*b"EVA_")]);
    state.push(command_47(&broad, None)?, 8)?;
    state.push(command_47(&narrow, None)?, 8)?;
    assert_eq!(state.ops().len(), 2);
    assert_eq!(state.resolved(0, b"EVA_DOOR"), Some(1.0));

    // The shipped `arg 0x53` form (events 414/1, 502/3, 508/1): hide the named
    // object and disable its light shadow (0, name). The name compare is exact
    // over 16 bytes, and a name stops at the first light it matches.
    let shadow = command_47(
        &command(0x47, 0x53, vec![u32::from_le_bytes(*b"Lt01"), 0]),
        None,
    )?;
    assert_eq!(shadow.light_shadow_mode, Some(0));
    let request = LightShadowRequest {
        value: 0,
        name: shadow.name,
        name_len: shadow.name_len,
    };
    let names: [&[u8]; 4] = [b"Lt010", b"Lt01", b"Lt01\0junk", b"Lt02"];
    let mut casts = [true; 4];
    request.apply(names.iter().copied().zip(casts.iter_mut()));
    assert_eq!(casts, [true, false, true, true]);
    // A null name (the unnamed arm) walks every light.
    let all = LightShadowRequest {
        value: 1,
        name: [0; VISIBILITY_NAME_BYTES],
        name_len: 0,
    };
    all.apply(names.iter().copied().zip(casts.iter_mut()));
    assert_eq!(casts, [true; 4]);
    state.push_light_shadow(request, 8)?;
    assert_eq!(state.light_shadows(), &[request]);
    Ok(())
}

#[test]
fn command_4d_takes_an_explicit_start_vector_and_reports_the_other_elements() -> io::Result<()> {
    let word0 = u32::from_le_bytes([0x43, 0x00, 0x02, 0x00]);
    let request = command_4d(&command(
        0x4d,
        0x00,
        vec![
            word0,
            12,
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            0.5f32.to_bits(),
            0.25f32.to_bits(),
            0.125f32.to_bits(),
            0.75f32.to_bits(),
            0.0f32.to_bits(),
        ],
    ))?;
    let arm = request.colour.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "the colour arm was not decoded")
    })?;
    assert_eq!(arm.from, Some([1.0; 3]));
    assert_eq!(arm.to, [0.5, 0.25, 0.125]);
    assert_eq!(arm.flags & 1, 0);
    // transparency (bit 0) and visibility (bit 3) reported, not run on the
    // unnamed path; each reads its target after the colour arm, with the
    // absent start as -1.0.
    assert_eq!(request.unowned_elements, 0b1001);
    assert_eq!(
        request.transparency,
        Some(BackgroundScalarRateArm {
            flags: 0,
            index: 0,
            from: -1.0,
            to: 0.75,
        })
    );
    assert_eq!(
        request.visibility.map(|arm| (arm.from, arm.to)),
        Some((-1.0, 0.0))
    );
    assert_eq!(request.scale, None);
    assert_eq!(request.palette_morph, None);
    Ok(())
}

#[test]
fn command_4d_stop_reads_no_elements_and_selects_by_the_start_bits() -> io::Result<()> {
    // Colour index 2 (byte 0 bits 3..4), transparency, scale and visibility.
    let word0 = u32::from_le_bytes([0x01 | 0x10 | 0x20 | 0x02, 0x04, 0x01, 0x00]);
    let request = command_4d(&command(0x4d, 0x00, vec![word0, (-1i32) as u32]))?;
    assert!(request.stop);
    assert_eq!(
        request.colour, None,
        "the stop arm reads no element operand"
    );
    assert_eq!(
        request.stop_elements,
        Some(BackgroundAutoRateStop {
            colour: Some(Some(2)),
            transparency: Some(None),
            scale: true,
            palette_morph: false,
            visibility: true,
        })
    );
    // Argument bit 4 takes the rate from the resolved event value.
    let event = command(0x4d, 0x10, vec![0x01, 5]);
    assert!(command_4d(&event).is_err());
    let request = command_4d_with_event_value(&event, Some((-3i32) as u32))?;
    assert_eq!(
        request.stop_elements.map(|stop| stop.colour),
        Some(Some(None))
    );
    Ok(())
}

#[test]
fn command_49_sets_one_group_origin_and_keeps_the_last_writer() -> io::Result<()> {
    let words = |id: u32, position: [f32; 3]| {
        let mut words = vec![id];
        words.extend(position.map(f32::to_bits));
        words
    };
    let first = command_49(&command(0x49, 0x02, words(0x0305, [1.0, 2.0, 3.0])))?;
    assert_eq!((first.slot, first.kind, first.id), (0, 2, 5));
    assert_eq!(first.position(), [1.0, 2.0, 3.0]);
    let mut table = LandscapeVisibility::default();
    table.push_position(first, 8)?;
    table.push_position(
        command_49(&command(0x49, 0x02, words(5, [4.0, 5.0, 6.0])))?,
        8,
    )?;
    assert_eq!(table.positions().len(), 1);
    assert_eq!(table.positions()[0].position(), [4.0, 5.0, 6.0]);
    table.clear();
    assert!(table.positions().is_empty());
    assert!(command_49(&command(0x49, 0, vec![1, 0])).is_err());
    Ok(())
}

/// Command 0x4e selector 0 reads object flag bit 0. The no-render flag reaches
/// categories 0/2/3 except types 0x17/0x0A; the background zone change every
/// "Zone" object, showing those whose digits before '_' name the zone. The
/// later of the two writers holds.
#[test]
fn zone_and_display_writes_order_an_objects_no_render_bit() {
    let mut state = BackgroundVisibility::default();
    assert!(!state.object_no_render(0, b"Zone12_a", 0, 1));
    state.change_zone(0, 2);
    assert_eq!(state.zone(0), 2);
    assert!(!state.object_no_render(0, b"Zone12_a", 0, 1));
    assert!(state.object_no_render(0, b"Zone3_2", 0, 1));
    assert!(!state.object_no_render(0, b"Floor", 0, 1));
    state.set_display(0, false);
    assert!(state.object_no_render(0, b"Zone12_a", 0, 1));
    assert!(!state.object_no_render(0, b"Zone12_a", 1, 1));
    assert!(!state.object_no_render(0, b"Light", 0, 0x0a));
    state.change_zone(0, 3);
    assert!(!state.object_no_render(0, b"Zone3_2", 0, 1));
    assert!(state.object_no_render(0, b"Floor", 0, 1));
    assert_eq!(state.zone_hidden(0, b"Zone12_a"), Some(true));
    state.clear();
    assert_eq!(state.zone(0), 0);
}

const MAP: u32 = 7;

fn node(name: &[u8], node_type: u8) -> VisibilityObject {
    VisibilityObject::new(name, 0, node_type)
}

fn child_of(mut object: VisibilityObject, parent: u32) -> VisibilityObject {
    object.parent = Some(parent);
    object.inherits = true;
    object
}

fn with_children(mut object: VisibilityObject, children: &[u32]) -> VisibilityObject {
    object.children = children.to_vec();
    object.child_count = children.len() as i16;
    object
}

fn gated(mut object: VisibilityObject, renderer: bool) -> VisibilityObject {
    object.gated = true;
    object.renderer = renderer;
    object
}

fn emitter(name: &[u8], together: bool, engine: Option<VisibilityEngine>) -> VisibilityObject {
    let mut object = node(name, 0x0a);
    object.emitter = Some(VisibilityEmitter {
        together,
        partner: None,
        engine,
    });
    object
}

fn sharing(name: &[u8], partner: u32) -> VisibilityObject {
    let mut object = node(name, 0x0a);
    object.emitter = Some(VisibilityEmitter {
        together: true,
        partner: Some(partner),
        engine: None,
    });
    object
}

fn picture_rows(
    tree: &VisibilityTree,
    inputs: &VisibilityInputs,
    state: &ObjectVisibility,
) -> io::Result<Vec<ObjectVisibilityRow>> {
    let mut rows = Vec::new();
    tree.resolve(inputs, state, MAP, &mut rows)?;
    Ok(rows)
}

fn engine(parent: Option<u32>, gated: bool) -> Option<VisibilityEngine> {
    Some(VisibilityEngine {
        parent,
        inherits: parent.is_some(),
        gated,
    })
}

fn tree(objects: Vec<VisibilityObject>) -> io::Result<VisibilityTree> {
    VisibilityTree::from_objects(objects, Vec::new())
}

fn named(name: &[u8], value: f32, with_children: bool) -> VisibilityRequest {
    let mut bytes = [0u8; VISIBILITY_NAME_BYTES];
    bytes[..name.len()].copy_from_slice(name);
    VisibilityRequest {
        slot: 0,
        target: VisibilityTarget::Named,
        value,
        with_children,
        light_shadow_mode: None,
        name: bytes,
        name_len: name.len(),
    }
}

fn sampled(values: &[(usize, f32)]) -> VisibilityInputs {
    let mut inputs = VisibilityInputs::default();
    for &(node, value) in values {
        if inputs.sampled.len() <= node {
            inputs.sampled.resize(node + 1, None);
        }
        inputs.sampled[node] = Some(value);
    }
    inputs
}

fn written(state: &ObjectVisibility, node: u32) -> Option<(f32, bool)> {
    state
        .explicit(MAP, node, false)
        .map(|write| (write.value, write.latch))
}

fn engine_written(state: &ObjectVisibility, node: u32) -> Option<(f32, bool)> {
    state
        .explicit(MAP, node, true)
        .map(|write| (write.value, write.latch))
}

#[test]
fn a_child_request_walks_child_arrays_through_modifiers_and_type_0x17() -> io::Result<()> {
    let tree = tree(vec![
        with_children(node(b"ROOT", 2), &[1, 3]),
        with_children(node(b"MOD", 0x40), &[2]),
        node(b"LEAF", 2),
        with_children(node(b"SKIP", 0x17), &[4]),
        node(b"DEEP", 2),
    ])?;
    let mut state = ObjectVisibility::default();
    let writes = tree.resolve_named(
        &named(b"ROOT", 0.0, true),
        &VisibilityInputs::default(),
        MAP,
        &mut state,
    )?;
    assert_eq!(writes, 3);
    for hit in [0, 2, 4] {
        assert_eq!(written(&state, hit), Some((0.0, true)), "node {hit}");
    }
    assert_eq!(written(&state, 1), None);
    assert_eq!(written(&state, 3), None);
    Ok(())
}

#[test]
fn category_1_and_type_0x17_roots_are_skipped_but_a_walk_sets_a_present_category_1_object()
-> io::Result<()> {
    let tree = tree(vec![
        with_children(node(b"A_ROOT", 2), &[1]),
        VisibilityObject::new(b"A_CAT1", 1, 4),
        node(b"A_17", 0x17),
    ])?;
    let mut state = ObjectVisibility::default();
    let request = named(b"A_", 0.0, true);
    let inputs = VisibilityInputs::default();
    assert_eq!(tree.resolve_named(&request, &inputs, MAP, &mut state)?, 2);
    assert!(written(&state, 1).is_some());
    assert_eq!(written(&state, 2), None);
    // Without the walk the category 1 object takes nothing.
    let mut state = ObjectVisibility::default();
    let request = named(b"A_CAT1", 0.0, false);
    assert_eq!(tree.resolve_named(&request, &inputs, MAP, &mut state)?, 0);
    Ok(())
}

#[test]
fn a_walk_skips_the_write_of_an_absent_object_and_still_recurses() -> io::Result<()> {
    let tree = tree(vec![
        with_children(node(b"W_ROOT", 2), &[1]),
        with_children(node(b"W_GONE", 4), &[2]),
        node(b"W_LEAF", 2),
    ])?;
    assert!(!tree.objects()[1].present);
    let mut state = ObjectVisibility::default();
    let request = named(b"W_ROOT", 0.0, true);
    tree.resolve_named(&request, &VisibilityInputs::default(), MAP, &mut state)?;
    assert!(written(&state, 0).is_some());
    assert_eq!(written(&state, 1), None);
    assert!(written(&state, 2).is_some());
    Ok(())
}

#[test]
fn an_absent_object_is_never_an_inherited_parent() -> io::Result<()> {
    let mut absent = node(b"P", 4);
    absent.stored = 0.0;
    let tree = tree(vec![absent, child_of(node(b"C", 2), 0)])?;
    let mut state = ObjectVisibility::default();
    tree.resolve_named(
        &named(b"C", 1.0, false),
        &VisibilityInputs::default(),
        MAP,
        &mut state,
    )?;
    assert_eq!(written(&state, 1), Some((1.0, false)));
    Ok(())
}

#[test]
fn a_together_emitter_root_takes_no_write_but_its_named_children_still_match_as_roots()
-> io::Result<()> {
    let tree = tree(vec![
        emitter(b"E_PART", false, engine(None, false)),
        with_children(emitter(b"E_TOG", true, None), &[2]),
        node(b"E_CHILD", 2),
    ])?;
    let mut state = ObjectVisibility::default();
    let request = named(b"E_", 0.0, true);
    tree.resolve_named(&request, &VisibilityInputs::default(), MAP, &mut state)?;
    assert_eq!(engine_written(&state, 0), Some((0.0, true)));
    assert_eq!(written(&state, 0), None);
    assert_eq!(written(&state, 1), None);
    assert_eq!(engine_written(&state, 1), None);
    assert_eq!(written(&state, 2), Some((0.0, true)));
    Ok(())
}

#[test]
fn an_engineless_emitter_root_is_skipped() -> io::Result<()> {
    let tree = tree(vec![emitter(b"N_EMIT", false, None)])?;
    let mut state = ObjectVisibility::default();
    let request = named(b"N_", 0.0, false);
    assert_eq!(
        tree.resolve_named(&request, &VisibilityInputs::default(), MAP, &mut state)?,
        0
    );
    assert!(state.writes_for(MAP).is_empty());
    Ok(())
}

#[test]
fn a_non_together_emitter_root_writes_its_engine_then_its_children() -> io::Result<()> {
    let tree = tree(vec![
        with_children(emitter(b"X_EMIT", false, engine(None, false)), &[1]),
        node(b"Y_CHILD", 2),
    ])?;
    let mut state = ObjectVisibility::default();
    let request = named(b"X_", 0.0, true);
    tree.resolve_named(&request, &VisibilityInputs::default(), MAP, &mut state)?;
    let order: Vec<(u32, bool)> = state
        .writes_for(MAP)
        .iter()
        .map(|write| (write.node, write.engine))
        .collect();
    assert_eq!(order, [(0, true), (1, false)]);
    Ok(())
}

#[test]
fn the_latch_uses_the_inherited_visibility_at_call_time() -> io::Result<()> {
    let tree = tree(vec![node(b"PARENT", 2), child_of(node(b"CHILD", 2), 0)])?;
    let request = named(b"CHILD", 1.0, false);
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&request, &sampled(&[(0, 0.25)]), MAP, &mut state)?;
    assert_eq!(written(&state, 1), Some((1.0, true)));
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&request, &VisibilityInputs::default(), MAP, &mut state)?;
    assert_eq!(written(&state, 1), Some((1.0, false)));
    Ok(())
}

#[test]
fn the_latch_follows_a_runtime_link_parent() -> io::Result<()> {
    let tree = tree(vec![
        node(b"LINKED", 2),
        node(b"STATIC", 2),
        child_of(node(b"KID", 2), 1),
    ])?;
    let request = named(b"KID", 1.0, false);
    let mut inputs = sampled(&[(0, 0.0)]);
    inputs.links = vec![None, None, Some(0)];
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&request, &inputs, MAP, &mut state)?;
    assert_eq!(written(&state, 2), Some((1.0, true)));
    inputs.links.clear();
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&request, &inputs, MAP, &mut state)?;
    assert_eq!(written(&state, 2), Some((1.0, false)));
    Ok(())
}

#[test]
fn a_same_stage_explicit_write_beats_the_saf_value_and_an_older_one_does_not() -> io::Result<()> {
    let tree = tree(vec![node(b"PAR", 2), child_of(node(b"SON", 2), 0)])?;
    let inputs = sampled(&[(0, 1.0)]);
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&named(b"PAR", 0.0, false), &inputs, MAP, &mut state)?;
    tree.resolve_named(&named(b"SON", 1.0, false), &inputs, MAP, &mut state)?;
    assert_eq!(written(&state, 1), Some((1.0, true)));
    state.advance_stage();
    tree.resolve_named(&named(b"SON", 1.0, false), &inputs, MAP, &mut state)?;
    assert_eq!(written(&state, 1), Some((1.0, false)));
    Ok(())
}

#[test]
fn a_rate_value_beats_the_saf_value() -> io::Result<()> {
    let tree = tree(vec![node(b"PAR", 2), child_of(node(b"SON", 2), 0)])?;
    let mut inputs = sampled(&[(0, 1.0)]);
    inputs.rates = vec![Some(0.0)];
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&named(b"SON", 1.0, false), &inputs, MAP, &mut state)?;
    assert_eq!(written(&state, 1), Some((1.0, true)));
    Ok(())
}

#[test]
fn an_empty_name_reaches_every_root() -> io::Result<()> {
    let tree = tree(vec![node(b"AAA", 2), node(b"BBB", 2), node(b"CCC", 0x41)])?;
    let mut state = ObjectVisibility::default();
    let request = named(b"", 0.0, false);
    assert_eq!(
        tree.resolve_named(&request, &VisibilityInputs::default(), MAP, &mut state)?,
        2
    );
    assert_eq!(written(&state, 2), None);
    Ok(())
}

#[test]
fn a_negative_child_count_takes_the_with_child_path() -> io::Result<()> {
    let mut negative = node(b"NEG", 2);
    negative.child_count = -1;
    let tree = tree(vec![negative])?;
    let mut state = ObjectVisibility::default();
    let request = named(b"NEG", 0.0, true);
    assert_eq!(
        tree.resolve_named(&request, &VisibilityInputs::default(), MAP, &mut state)?,
        1
    );
    assert_eq!(written(&state, 0), Some((0.0, true)));
    Ok(())
}

#[test]
fn gated_renderer_follows_inherited_every_run_and_a_gated_non_renderer_keeps_its_latch()
-> io::Result<()> {
    let tree = tree(vec![
        node(b"P", 2),
        gated(child_of(node(b"R", 2), 0), true),
        gated(child_of(node(b"N", 2), 0), false),
    ])?;
    let state = ObjectVisibility::default();
    let inputs = sampled(&[(0, 0.0)]);
    assert!(tree.hidden_40(1, false, &inputs, &state, MAP)?);
    assert!(!tree.hidden_40(2, false, &inputs, &state, MAP)?);
    Ok(())
}

#[test]
fn a_gated_non_renderer_written_every_run_uses_value_times_inherited() -> io::Result<()> {
    let tree = tree(vec![
        node(b"P", 2),
        gated(child_of(node(b"N", 2), 0), false),
        gated(child_of(node(b"R", 2), 0), true),
    ])?;
    let state = ObjectVisibility::default();
    let inputs = sampled(&[(1, 0.6), (2, 0.6)]);
    // 0.6 * (0.6 * 1.0) is below one half; the renderer reads 0.6 alone.
    assert!(tree.hidden_40(1, false, &inputs, &state, MAP)?);
    assert!(!tree.hidden_40(2, false, &inputs, &state, MAP)?);
    Ok(())
}

#[test]
fn a_rate_armed_object_stops_inheriting() -> io::Result<()> {
    let mut armed = child_of(node(b"A", 2), 0);
    armed.renderer = true;
    let tree = tree(vec![
        node(b"P", 2),
        armed,
        gated(child_of(node(b"G", 2), 0), true),
    ])?;
    let state = ObjectVisibility::default();
    let mut inputs = sampled(&[(0, 0.0)]);
    inputs.rates = vec![None, Some(1.0)];
    assert!(!tree.hidden_40(1, false, &inputs, &state, MAP)?);
    assert!(tree.hidden_40(2, false, &inputs, &state, MAP)?);
    Ok(())
}

#[test]
fn a_gated_engine_recomputes_and_an_ungated_engine_latches() -> io::Result<()> {
    let tree = tree(vec![
        node(b"P", 2),
        emitter(b"G_EMIT", false, engine(Some(0), true)),
        emitter(b"U_EMIT", false, engine(Some(0), false)),
    ])?;
    let mut state = ObjectVisibility::default();
    let dark = sampled(&[(0, 0.0)]);
    tree.resolve_named(&named(b"G_EMIT", 1.0, false), &dark, MAP, &mut state)?;
    tree.resolve_named(&named(b"U_EMIT", 1.0, false), &dark, MAP, &mut state)?;
    assert_eq!(engine_written(&state, 1), Some((1.0, true)));
    assert_eq!(engine_written(&state, 2), Some((1.0, true)));
    let lit = sampled(&[(0, 1.0)]);
    assert!(!tree.hidden_40(1, true, &lit, &state, MAP)?);
    assert!(tree.hidden_40(2, true, &lit, &state, MAP)?);
    Ok(())
}

#[test]
fn a_together_emitter_reads_its_partner_engine() -> io::Result<()> {
    // The partner is a sibling under Root, not the together emitter's parent.
    let tree = tree(vec![
        with_children(node(b"Root", 2), &[1, 2]),
        child_of(emitter(b"OWNER", false, engine(None, false)), 0),
        child_of(sharing(b"SHARE", 1), 0),
        emitter(b"LONE", false, None),
    ])?;
    assert_eq!(tree.engine_node(1), Some(1));
    assert_eq!(tree.engine_node(2), Some(1));
    assert_eq!(tree.engine_node(3), None);
    let mut state = ObjectVisibility::default();
    let inputs = VisibilityInputs::default();
    tree.resolve_named(&named(b"OWNER", 0.0, false), &inputs, MAP, &mut state)?;
    let engine = tree
        .engine_node(2)
        .ok_or_else(|| io::Error::other("the together emitter has no engine"))?;
    assert!(tree.hidden_40(engine, true, &inputs, &state, MAP)?);
    // The together emitter itself takes no write.
    tree.resolve_named(&named(b"SHARE", 1.0, false), &inputs, MAP, &mut state)?;
    assert_eq!(engine_written(&state, 2), None);
    assert!(tree.hidden_40(engine, true, &inputs, &state, MAP)?);
    Ok(())
}

#[test]
fn a_together_partner_outside_the_tree_is_refused() {
    let owner = || emitter(b"OWNER", false, engine(None, false));
    assert!(tree(vec![owner(), sharing(b"FAR", 9)]).is_err());
    // A partner that shares an engine itself, or has none, is refused too.
    assert!(tree(vec![owner(), sharing(b"A", 0), sharing(b"B", 1)]).is_err());
    assert!(tree(vec![emitter(b"BARE", false, None), sharing(b"C", 0)]).is_err());
    assert!(tree(vec![owner(), sharing(b"OK", 0)]).is_ok());
}

#[test]
fn resolve_matches_hidden_40_for_every_object() -> io::Result<()> {
    let mut stored_hidden = gated(node(b"SPAWN", 1), true);
    stored_hidden.stored = 0.0;
    let mut armed = child_of(node(b"ARMED", 2), 0);
    armed.renderer = true;
    let group = VisibilityAttachment {
        kind: 1,
        id: 5,
        authored_hidden: true,
        node: Some(5),
    };
    let tree = VisibilityTree::from_objects(
        vec![
            node(b"P", 2),
            gated(child_of(node(b"R", 2), 0), true),
            gated(child_of(node(b"N", 2), 0), false),
            stored_hidden,
            armed,
            node(b"RLF_E05", 2),
            child_of(node(b"U", 2), 0),
        ],
        vec![group],
    )?;
    let mut inputs = sampled(&[(0, 0.25), (2, 0.4)]);
    inputs.rates = vec![None, None, None, None, Some(1.0)];
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&named(b"U", 0.0, false), &inputs, MAP, &mut state)?;
    state.advance_stage();
    let rows = picture_rows(&tree, &inputs, &state)?;
    assert_eq!(rows.len(), tree.objects().len());
    for (node, row) in rows.iter().enumerate() {
        let node = node as u32;
        assert_eq!(
            row.hidden_40,
            tree.hidden_40(node, false, &inputs, &state, MAP)?,
            "node {node}"
        );
        assert_eq!(row.gated_renderer, tree.gated_renderer(node, &inputs));
    }
    assert!(rows[1].hidden_40 && rows[1].gated_renderer);
    assert!(rows[3].hidden_40 && rows[3].gated_renderer);
    assert!(rows[4].gated_renderer && !rows[4].hidden_40);
    assert!(rows[5].hidden_40 && !rows[5].gated_renderer);
    assert!(rows[6].hidden_40 && !rows[6].gated_renderer);
    Ok(())
}

#[test]
fn a_write_equal_to_the_lane_takes_no_value_row() -> io::Result<()> {
    let mut chest = gated(node(b"CHEST", 1), true);
    chest.stored = 0.0;
    let tree = tree(vec![node(b"LID", 2), chest, node(b"DOOR", 2)])?;
    let inputs = sampled(&[(2, 0.0)]);
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&named(b"LID", 1.0, false), &inputs, MAP, &mut state)?;
    tree.resolve_named(&named(b"CHEST", 1.0, false), &inputs, MAP, &mut state)?;
    tree.resolve_named(&named(b"DOOR", 1.0, false), &inputs, MAP, &mut state)?;
    let rows = picture_rows(&tree, &inputs, &state)?;
    // The lid's write equals its stored one; the chest's differs.
    assert_eq!(rows[0].value, None);
    assert_eq!(rows[1].value, Some(1.0));
    // A write made in this stage beats the animation's lane.
    assert_eq!(rows[2].value, Some(1.0));
    // Once the animation runs again, its lane stands.
    state.advance_stage();
    let rows = picture_rows(&tree, &inputs, &state)?;
    assert_eq!(rows[2].value, None);
    assert_eq!(rows[1].value, Some(1.0));
    Ok(())
}

#[test]
fn an_attached_object_is_seeded_and_the_tree_is_not_quiet() -> io::Result<()> {
    let mut camera = gated(node(b"RLF_Camera10x", 1), true);
    camera.stored = 1.0;
    let group = VisibilityAttachment {
        kind: 2,
        id: 10,
        authored_hidden: true,
        node: Some(0),
    };
    let tree = VisibilityTree::from_objects(vec![camera, node(b"OTHER", 2)], vec![group])?;
    assert!(tree.seeded(0));
    assert!(!tree.seeded(1));
    let state = ObjectVisibility::default();
    assert!(!tree.quiet(&state, MAP));
    let rows = picture_rows(&tree, &VisibilityInputs::default(), &state)?;
    // The seed's 0 reaches the picture as a value; the gate draws by it.
    assert_eq!(rows[0].value, Some(0.0));
    assert!(rows[0].gated_renderer);
    assert_eq!(rows[1].value, None);
    Ok(())
}

#[test]
fn a_rate_armed_mesh_is_a_gated_renderer_and_takes_no_value_row() -> io::Result<()> {
    let mut mesh = node(b"MESH", 1);
    mesh.renderer = true;
    let tree = tree(vec![mesh])?;
    let mut state = ObjectVisibility::default();
    let unarmed = VisibilityInputs::default();
    tree.resolve_named(&named(b"MESH", 1.0, false), &unarmed, MAP, &mut state)?;
    state.advance_stage();
    let inputs = VisibilityInputs {
        rates: vec![Some(0.0)],
        ..Default::default()
    };
    assert!(!tree.gated_renderer(0, &unarmed));
    assert!(tree.gated_renderer(0, &inputs));
    let rows = picture_rows(&tree, &inputs, &state)?;
    assert_eq!(rows[0].value, None);
    assert!(rows[0].hidden_40);
    assert!(rows[0].gated_renderer);
    Ok(())
}

#[test]
fn quiet_without_writes_seeds_or_latches() -> io::Result<()> {
    let plain = tree(vec![node(b"A", 2), gated(node(b"B", 1), true)])?;
    let mut state = ObjectVisibility::default();
    assert!(plain.quiet(&state, MAP));
    state.record(MAP, 0, false, 0.0, true)?;
    assert!(!plain.quiet(&state, MAP));
    assert!(plain.quiet(&state, MAP + 1));
    let mut spawn_hidden = gated(node(b"C", 1), true);
    spawn_hidden.stored = 0.0;
    let latched = tree(vec![spawn_hidden])?;
    assert!(!latched.quiet(&ObjectVisibility::default(), MAP));
    Ok(())
}

#[test]
fn find_matches_the_first_name_through_its_nul() -> io::Result<()> {
    let tree = tree(vec![
        node(b"ABC", 2),
        node(b"ABC", 2),
        node(b"AB", 2),
        node(b"SIXTEEN_BYTES_XY", 2),
    ])?;
    assert_eq!(tree.find(b"ABC\0junk"), Some(0));
    assert_eq!(tree.find(b"AB"), Some(2));
    assert_eq!(tree.find(b"A"), None);
    assert_eq!(tree.find(b"SIXTEEN_BYTES_XYZ"), Some(3));
    let mut padded = [0u8; 16];
    padded[..2].copy_from_slice(b"AB");
    assert_eq!(tree.find(&padded), Some(2));
    Ok(())
}

#[test]
fn attached_node_matches_the_group_kind_low_two_bits() -> io::Result<()> {
    let groups = vec![
        VisibilityAttachment {
            kind: 5,
            id: 3,
            authored_hidden: false,
            node: Some(0),
        },
        VisibilityAttachment {
            kind: 2,
            id: 4,
            authored_hidden: false,
            node: None,
        },
        VisibilityAttachment {
            kind: 2,
            id: 4,
            authored_hidden: false,
            node: Some(1),
        },
    ];
    let tree = VisibilityTree::from_objects(vec![node(b"X", 2), node(b"Y", 2)], groups)?;
    assert_eq!(tree.attached_node(1, 3), Some(0));
    // A kind with bit 2 set never matches the masked kind bits.
    assert_eq!(tree.attached_node(5, 3), None);
    // Only the first group of a kind and id is found.
    assert_eq!(tree.attached_node(2, 4), None);
    Ok(())
}

#[test]
fn resolve_reuses_one_chain_buffer() -> io::Result<()> {
    let mut objects = vec![node(b"TOP", 2)];
    for depth in 1..8u32 {
        objects.push(gated(child_of(node(b"LINK", 2), depth - 1), true));
    }
    let tree = tree(objects)?;
    let inputs = sampled(&[(0, 0.9), (3, 0.8), (6, 0.7), (7, 0.9)]);
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&named(b"TOP", 0.95, false), &inputs, MAP, &mut state)?;
    let rows = picture_rows(&tree, &inputs, &state)?;
    for (node, row) in rows.iter().enumerate() {
        let node = node as u32;
        assert_eq!(
            row.hidden_40,
            tree.hidden_40(node, false, &inputs, &state, MAP)?,
            "node {node}"
        );
    }
    // 0.95 * 0.8 * 0.7 is above one half; one more 0.9 is below it.
    assert!(!rows[6].hidden_40);
    assert!(rows[7].hidden_40);
    Ok(())
}

#[test]
fn attach_seed_shows_a_gated_object_stored_at_0_in_an_unflagged_group() -> io::Result<()> {
    let mut mesh = gated(node(b"RLF_A01", 1), true);
    mesh.stored = 0.0;
    let alone = VisibilityTree::from_objects(vec![mesh.clone()], Vec::new())?;
    assert_eq!(alone.base(0), Some((0.0, true)));
    let group = VisibilityAttachment {
        kind: 1,
        id: 1,
        authored_hidden: false,
        node: Some(0),
    };
    let attached = VisibilityTree::from_objects(vec![mesh], vec![group])?;
    assert_eq!(attached.base(0), Some((1.0, false)));
    let state = ObjectVisibility::default();
    let inputs = VisibilityInputs::default();
    assert!(!attached.hidden_40(0, false, &inputs, &state, MAP)?);
    assert!(alone.hidden_40(0, false, &inputs, &state, MAP)?);
    Ok(())
}

#[test]
fn attach_seed_hides_an_object_in_an_authored_hidden_group() -> io::Result<()> {
    let group = VisibilityAttachment {
        kind: 0,
        id: 2,
        authored_hidden: true,
        node: Some(0),
    };
    let tree = VisibilityTree::from_objects(vec![node(b"RLF_W02", 2)], vec![group])?;
    assert_eq!(tree.base(0), Some((0.0, true)));
    let state = ObjectVisibility::default();
    assert!(tree.hidden_40(0, false, &VisibilityInputs::default(), &state, MAP)?);
    Ok(())
}

#[test]
fn the_last_matching_group_wins_the_attach_seed() -> io::Result<()> {
    let first = VisibilityAttachment {
        kind: 0,
        id: 2,
        authored_hidden: true,
        node: Some(0),
    };
    let second = VisibilityAttachment {
        kind: 1,
        id: 2,
        authored_hidden: false,
        node: Some(0),
    };
    let tree = VisibilityTree::from_objects(vec![node(b"RLF_X02", 2)], vec![first, second])?;
    assert_eq!(tree.base(0), Some((1.0, false)));
    assert_eq!(tree.attached_node(0, 2), Some(0));
    assert_eq!(tree.attached_node(2, 2), None);
    Ok(())
}

#[test]
fn landscape_and_named_writes_are_last_writer_wins() -> io::Result<()> {
    let group = VisibilityAttachment {
        kind: 1,
        id: 3,
        authored_hidden: false,
        node: Some(0),
    };
    let tree = VisibilityTree::from_objects(vec![node(b"RLF_A03", 2)], vec![group])?;
    let inputs = VisibilityInputs::default();
    let mut state = ObjectVisibility::default();
    tree.resolve_named(&named(b"RLF_A03", 0.0, false), &inputs, MAP, &mut state)?;
    tree.write_attached(0, false, &inputs, MAP, &mut state)?;
    assert!(!tree.hidden_40(0, false, &inputs, &state, MAP)?);
    tree.write_attached(0, true, &inputs, MAP, &mut state)?;
    tree.resolve_named(&named(b"RLF_A03", 1.0, false), &inputs, MAP, &mut state)?;
    assert!(!tree.hidden_40(0, false, &inputs, &state, MAP)?);
    assert_eq!(written(&state, 0), Some((1.0, false)));
    Ok(())
}

#[test]
fn a_landscape_hide_of_a_parent_hides_gated_inheriting_renderers_only() -> io::Result<()> {
    let group = VisibilityAttachment {
        kind: 1,
        id: 4,
        authored_hidden: false,
        node: Some(0),
    };
    let tree = VisibilityTree::from_objects(
        vec![
            node(b"RLF_A04", 2),
            gated(child_of(node(b"MESH", 2), 0), true),
            gated(child_of(node(b"DUMMY", 2), 0), false),
        ],
        vec![group],
    )?;
    let inputs = VisibilityInputs::default();
    let mut state = ObjectVisibility::default();
    tree.write_attached(0, true, &inputs, MAP, &mut state)?;
    assert!(tree.hidden_40(1, false, &inputs, &state, MAP)?);
    assert!(!tree.hidden_40(2, false, &inputs, &state, MAP)?);
    Ok(())
}

#[test]
fn named_states_from_another_map_are_ignored() -> io::Result<()> {
    let tree = tree(vec![node(b"OBJ", 2)])?;
    let mut state = ObjectVisibility::default();
    state.record(MAP, 0, false, 0.0, true)?;
    let inputs = VisibilityInputs::default();
    assert!(tree.hidden_40(0, false, &inputs, &state, MAP)?);
    assert!(!tree.hidden_40(0, false, &inputs, &state, MAP + 1)?);
    assert!(state.writes_for(MAP + 1).is_empty());
    state.record(MAP + 1, 0, false, 1.0, false)?;
    assert!(state.writes_for(MAP).is_empty());
    Ok(())
}

#[test]
fn object_visibility_digest_folds_only_live_writes() -> io::Result<()> {
    let mut words = Vec::new();
    let mut state = ObjectVisibility::default();
    state.advance_stage();
    state.fold_digest(&mut |word| words.push(word));
    assert!(words.is_empty(), "no writes leave the digest unchanged");
    state.record(MAP, 3, false, 0.0, true)?;
    state.fold_digest(&mut |word| words.push(word));
    assert_eq!(words, [0x4f56_0047, MAP, 3, 0, 0b11]);
    state.clear_writes();
    assert_eq!(state.map(), None);
    assert_eq!(state.stage(), 1);
    Ok(())
}

#[test]
fn a_link_outside_the_tree_is_refused() {
    let broken = child_of(node(b"C", 2), 5);
    assert!(VisibilityTree::from_objects(vec![broken], Vec::new()).is_err());
}

#[test]
fn landscape_enable_request_opens_set_bits() {
    for (index, hidden) in [false, true, false, true].into_iter().enumerate() {
        let request = landscape_enable_request(index as u8, 0b0101);
        assert_eq!((request.slot, request.kind), (0, 0));
        assert_eq!(request.id, 0x5a + index as u8);
        assert_eq!(request.hidden, hidden, "group {index}");
    }
    // Only bits 0..3 select: a mask above them closes all four.
    assert!((0..4).all(|index| landscape_enable_request(index, 0xf0).hidden));
}

#[test]
fn group_hidden_reads_the_last_write() -> io::Result<()> {
    let mut state = LandscapeVisibility::default();
    assert_eq!(state.group_hidden(0, 0, 0x5a), None);
    state.push(landscape_enable_request(0, 0), 8)?;
    assert_eq!(state.group_hidden(0, 0, 0x5a), Some(true));
    state.push(landscape_enable_request(0, 1), 8)?;
    assert_eq!(state.group_hidden(0, 0, 0x5a), Some(false));
    // Another kind or slot is another group.
    assert_eq!(state.group_hidden(0, 1, 0x5a), None);
    assert_eq!(state.group_hidden(1, 0, 0x5a), None);
    Ok(())
}

fn lod_group(levels: Vec<Vec<u32>>, never_shown: Vec<u32>) -> crate::lod::LodGroup {
    crate::lod::LodGroup {
        node_index: 0,
        point: [0.0; 3],
        ranges: vec![(0.5, 1.0), (0.0, 0.5)],
        levels,
        never_shown,
    }
}

#[test]
fn lod_groups_outside_the_tree_are_refused() -> io::Result<()> {
    let accepts = |group: crate::lod::LodGroup| -> io::Result<bool> {
        let objects = vec![node(b"GROUP", 7), node(b"NEAR", 8), node(b"FAR", 8)];
        Ok(tree(objects)?.with_lod_groups(vec![group]).is_ok())
    };
    let inside = lod_group(vec![vec![1], vec![2]], Vec::new());
    assert!(accepts(inside.clone())?);
    assert!(!accepts(lod_group(vec![vec![1], vec![3]], Vec::new()))?);
    assert!(!accepts(lod_group(vec![vec![1]], vec![3]))?);
    let mut group = inside;
    group.node_index = 3;
    assert!(!accepts(group)?);
    Ok(())
}

#[test]
fn lod_groups_ride_the_tree_and_count_in_retained_bytes() -> io::Result<()> {
    let objects = vec![node(b"GROUP", 7), node(b"NEAR", 8), node(b"FAR", 8)];
    let plain = tree(objects)?;
    assert!(plain.lod_groups().is_empty());
    let group = lod_group(vec![vec![1], vec![2]], Vec::new());
    let with = plain.clone().with_lod_groups(vec![group.clone()])?;
    assert_eq!(with.lod_groups(), [group]);
    assert!(with.retained_bytes() > plain.retained_bytes());
    Ok(())
}
