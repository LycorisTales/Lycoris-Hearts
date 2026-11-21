use lycoris_core::GameBuild;
use lycoris_engine::accuracy::AccuracyPolicy;
use lycoris_engine::background::{
    self, BackgroundSlot, BackgroundSlots, BackgroundVisibility, VisibilityAttachment,
    VisibilityInputs, VisibilityObject, VisibilityRequest, VisibilityTarget, VisibilityTree,
};
use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::commands::request::{EngineRequest, RequestOrigin};
use lycoris_engine::world::{EventAssets, MapResource, PlaybackPolicy, World};
use std::{io, sync::Arc};

/// The operand words 500/13 carries for both calls, little-endian.
const EVA_PIC03_OPERANDS: [u32; 4] = [0x5f41_5645, 0x3063_6970, 0xcccc_0033, 0xcccc_cccc];

/// Map 6's node 66, sixteen bytes as the FSS tree stores them.
const NODE_EVA_PIC03: [u8; 16] = *b"EVA_pic03\0\0\0\0\0\0\0";

fn command(argument: u8, operands: &[u32]) -> DecodedCommand {
    let count = u8::try_from(operands.len()).unwrap_or(0);
    DecodedCommand {
        offset: 0,
        header: 0x47 | (u32::from(count) << 8) | (u32::from(argument) << 16),
        opcode: 0x47,
        argument,
        operand_count: count,
        keep_going: true,
        operands: operands.to_vec(),
    }
}

fn decode(argument: u8, operands: &[u32]) -> io::Result<VisibilityRequest> {
    background::command_47(&command(argument, operands), None)
}

/// The unnamed arm writes the whole background's render flag, and it is a
/// different piece of state from any name.
#[test]
fn the_unnamed_arm_writes_the_whole_background() -> io::Result<()> {
    let mut state = BackgroundVisibility::default();
    if state.display(0).is_some() {
        return Err(io::Error::other("nothing is written before a call"));
    }
    let request = decode(0x01, &[])?;
    if request.target != VisibilityTarget::Background {
        return Err(io::Error::other("argument 1 is mode 0"));
    }

    state.set_display(0, request.value >= 0.5);
    if state.display(0) != Some(false) {
        return Err(io::Error::other("argument 1 hides the whole background"));
    }
    state.set_display(0, decode(0x00, &[])?.value >= 0.5);
    if state.display(0) != Some(true) {
        return Err(io::Error::other("argument 0 shows it again"));
    }
    Ok(())
}

/// The retained ordered history is bounded and resolution is last-writer-wins,
/// so a looping script cannot grow it and overlapping engine prefixes remain
/// reproducible.
#[test]
fn the_history_is_bounded_and_last_writer_wins() -> io::Result<()> {
    let mut state = BackgroundVisibility::default();
    for _ in 0..64 {
        state.push(decode(65, &EVA_PIC03_OPERANDS)?, 4)?;
        state.push(decode(64, &EVA_PIC03_OPERANDS)?, 4)?;
    }
    if state.ops().len() != 4 {
        return Err(io::Error::other(
            "the ordered history retains exactly its configured bound",
        ));
    }
    if state.resolved(0, &NODE_EVA_PIC03) != Some(1.0) {
        return Err(io::Error::other("the last write stands"));
    }
    for index in 0..8u32 {
        // "AAA<digit>\0": three 'A's then one distinct digit, NUL terminated.
        let word = 0x0041_4141 | ((u32::from(b'0') + index) << 24);
        state.push(decode(65, &[word, 0])?, 4)?;
    }
    if state.ops().len() > 4 {
        return Err(io::Error::other("the retained history exceeded its bound"));
    }
    if state.dropped() == 0 {
        return Err(io::Error::other("a dropped row must be reported"));
    }
    Ok(())
}

const MAP: u32 = 41;

/// Slot 0's tree: an attached group object, a gated mesh and a gated dummy
/// under it.
fn landscape_tree() -> io::Result<Arc<VisibilityTree>> {
    let mut mesh = VisibilityObject::new(b"MESH", 0, 2);
    mesh.parent = Some(0);
    mesh.inherits = true;
    mesh.gated = true;
    mesh.renderer = true;
    let mut dummy = VisibilityObject::new(b"DUMMY", 0, 2);
    dummy.parent = Some(0);
    dummy.inherits = true;
    dummy.gated = true;
    let group = VisibilityAttachment {
        kind: 1,
        id: 3,
        authored_hidden: false,
        node: Some(0),
    };
    Ok(Arc::new(VisibilityTree::from_objects(
        vec![VisibilityObject::new(b"RLF_A03", 0, 2), mesh, dummy],
        vec![group],
    )?))
}

struct TreeAssets(Arc<VisibilityTree>);

impl EventAssets for TreeAssets {
    fn background_visibility_tree(&mut self, map: u32) -> io::Result<Option<Arc<VisibilityTree>>> {
        Ok((map == MAP).then(|| Arc::clone(&self.0)))
    }
}

fn world(attached: bool) -> World {
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = AccuracyPolicy::Preview;
    let mut world = World::new(GameBuild::Usa, policy);
    let empty = || BackgroundSlot {
        map: 0,
        status: 0,
        flags: 0,
        resource: None,
    };
    if attached {
        world.map.slots = BackgroundSlots::from_slots([
            BackgroundSlot {
                map: MAP as u16,
                status: 0x40,
                flags: 0,
                resource: Some(MapResource {
                    map: MAP,
                    serial: 1,
                    disk: None,
                }),
            },
            empty(),
            empty(),
            empty(),
        ]);
    }
    world
}

fn run(
    world: &mut World,
    assets: &mut TreeAssets,
    opcode: u8,
    argument: u8,
    operands: &[u32],
) -> io::Result<()> {
    let origin = RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 1,
        script: 1,
    };
    let command = crate::common::decoded_command(opcode, argument, operands);
    world.execute(assets, EngineRequest::from_family(origin, command))
}

/// "RLF_A03", NUL padded, as Command 0x47's four name words.
const RLF_A03: [u32; 4] = [0x5f46_4c52, 0x0033_3041, 0, 0];

fn written(world: &World, node: u32) -> Option<(f32, bool)> {
    world
        .map
        .object_visibility
        .explicit(MAP, node, false)
        .map(|write| (write.value, write.latch))
}

#[test]
fn a_named_request_with_no_slot_0_handler_records_only_the_history() -> io::Result<()> {
    let mut assets = TreeAssets(landscape_tree()?);
    let mut world = world(false);
    run(&mut world, &mut assets, 0x47, 0x41, &RLF_A03)?;
    assert_eq!(world.map.visibility.ops().len(), 1);
    assert!(world.map.object_visibility.writes_for(MAP).is_empty());
    Ok(())
}

#[test]
fn a_named_hide_then_a_landscape_show_of_the_same_object_shows_it() -> io::Result<()> {
    let mut assets = TreeAssets(landscape_tree()?);
    let mut world = world(true);
    run(&mut world, &mut assets, 0x47, 0x41, &RLF_A03)?;
    assert_eq!(written(&world, 0), Some((0.0, true)));
    run(&mut world, &mut assets, 0x48, 0x01, &[3])?;
    assert_eq!(written(&world, 0), Some((1.0, false)));
    Ok(())
}

#[test]
fn a_landscape_hide_then_a_named_show_shows_it() -> io::Result<()> {
    let mut assets = TreeAssets(landscape_tree()?);
    let mut world = world(true);
    run(&mut world, &mut assets, 0x48, 0x81, &[3])?;
    assert_eq!(written(&world, 0), Some((0.0, true)));
    run(&mut world, &mut assets, 0x47, 0x40, &RLF_A03)?;
    assert_eq!(written(&world, 0), Some((1.0, false)));
    Ok(())
}

#[test]
fn a_landscape_hide_of_a_parent_hides_its_gated_inheriting_renderer_only() -> io::Result<()> {
    let tree = landscape_tree()?;
    let mut assets = TreeAssets(Arc::clone(&tree));
    let mut world = world(true);
    run(&mut world, &mut assets, 0x48, 0x81, &[3])?;
    let inputs = VisibilityInputs::default();
    let state = &world.map.object_visibility;
    assert!(tree.hidden_40(1, false, &inputs, state, MAP)?);
    assert!(!tree.hidden_40(2, false, &inputs, state, MAP)?);
    Ok(())
}

#[test]
fn battle_group_hide_writes_each_attached_object() -> io::Result<()> {
    let tree = landscape_tree()?;
    let mut assets = TreeAssets(Arc::clone(&tree));
    let mut world = world(true);
    world.hide_landscape_groups(&mut assets, 1, 99)?;
    assert_eq!(world.map.landscape_visibility.ops().len(), 99);
    assert_eq!(written(&world, 0), Some((0.0, true)));
    let inputs = VisibilityInputs::default();
    let state = &world.map.object_visibility;
    // The gated inheriting mesh under the attached object is hidden with it.
    assert!(tree.hidden_40(1, false, &inputs, state, MAP)?);
    assert!(!tree.hidden_40(2, false, &inputs, state, MAP)?);
    Ok(())
}
