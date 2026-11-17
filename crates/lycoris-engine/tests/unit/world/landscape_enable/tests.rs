use super::*;
use crate::background::{
    BackgroundSlot, BackgroundSlots, VisibilityAttachment, VisibilityObject, VisibilityTree,
};
use crate::commands::DecodedCommand;
use crate::commands::request::{EngineRequest, RequestOrigin};
use crate::movement::GroundHit;
use crate::world::fall_ground::{
    GroundBinding, GroundFrame, PreparedFallGround, PreparedGroundSource,
};
use crate::world::field_landscape::Runtime;
use crate::world::map_object_animation::Frame;
use crate::world::{PlaybackPolicy, background_global};
use lycoris_core::GameBuild;

const MAP: u32 = 90;
const SERIAL: u64 = 4;

/// A provider whose landscape holds `present` of the groups 0x5A..0x5D.
#[derive(Default)]
struct Selectable {
    /// None is a provider with no prepared answer.
    present: Option<u8>,
    tree: Option<Arc<VisibilityTree>>,
    /// The selectable writes each apply saw, 0x5A first.
    applies: Vec<[Option<bool>; 4]>,
    /// What each apply answers; once they run out, no change.
    answers: Vec<bool>,
    captures: usize,
    /// The 0x5A write each Fall query frame carries.
    falls: Vec<Option<bool>>,
}

fn selectable(writes: &background::LandscapeVisibility) -> [Option<bool>; 4] {
    std::array::from_fn(|index| writes.group_hidden(0, 0, 0x5a + index as u8))
}

impl EventAssets for Selectable {
    fn background_visibility_tree(&mut self, map: u32) -> io::Result<Option<Arc<VisibilityTree>>> {
        Ok(self.tree.clone().filter(|_| map == MAP))
    }

    fn landscape_enable_groups(&mut self, map: u32) -> io::Result<Option<u8>> {
        Ok(self.present.filter(|_| map == MAP))
    }

    fn apply_landscape_enable(
        &mut self,
        resource: MapResource,
        _frame: Option<f32>,
        _day: f32,
        _objects: &[Frame],
        view: background::ObjectVisibilityView<'_>,
    ) -> io::Result<Option<bool>> {
        assert_eq!((resource.map, resource.serial), (MAP, SERIAL));
        self.applies.push(selectable(view.landscape));
        let changed = !self.answers.is_empty() && self.answers.remove(0);
        Ok(Some(changed))
    }

    fn capture_field_landscape(&mut self, _runtime: &mut Runtime) -> io::Result<bool> {
        self.captures += 1;
        Ok(true)
    }

    fn ground_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
    ) -> io::Result<Option<GroundHit>> {
        Ok(None)
    }

    fn prepare_native_fall_ground(
        &mut self,
        _binding: GroundBinding,
        _runtime: Option<&Runtime>,
        frame: &GroundFrame,
    ) -> io::Result<Box<dyn PreparedGroundSource>> {
        let seen = frame.landscape_visibility.group_hidden(0, 0, 0x5a);
        self.falls.push(seen);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the fixture only records the frame",
        ))
    }
}

fn slots(status: u16, serial: u64) -> BackgroundSlots<MapResource> {
    BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { MAP as u16 } else { 0 },
        status: if index == 0 { status } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(MapResource {
            map: MAP,
            serial,
            disk: None,
        }),
    }))
}

/// Slot 0 holds `MAP`'s attached landscape and displays it.
fn world() -> io::Result<World> {
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
    let mut world = World::new(GameBuild::Usa, policy);
    world.map.displayed = Some(MAP);
    world.map.slots = slots(0x40, SERIAL);
    let resource = MapResource {
        map: MAP,
        serial: SERIAL,
        disk: None,
    };
    background_global::attach_owner(
        &mut world.map.background_globals,
        resource,
        &background_global::PreparedRbad::Absent,
    )?;
    Ok(world)
}

/// RLF_Normal90 attached by group 0x5A, RLF_Normal91 by group 0x5B.
fn tree() -> io::Result<Arc<VisibilityTree>> {
    let group = |id, node| VisibilityAttachment {
        kind: 0,
        id,
        authored_hidden: false,
        node: Some(node),
    };
    let objects = vec![
        VisibilityObject::new(b"RLF_Normal90", 0, 2),
        VisibilityObject::new(b"RLF_Normal91", 0, 2),
    ];
    let groups = vec![group(0x5a, 0), group(0x5b, 1)];
    Ok(Arc::new(VisibilityTree::from_objects(objects, groups)?))
}

fn groups(world: &mut World, assets: &mut Selectable) -> io::Result<EnableGroups> {
    world
        .landscape_enable_groups(assets)?
        .ok_or_else(|| io::Error::other("the landscape holds no selectable group"))
}

fn ops(world: &World) -> [Option<bool>; 4] {
    selectable(&world.map.landscape_visibility)
}

fn written(world: &World, node: u32) -> Option<(f32, bool)> {
    world
        .map
        .object_visibility
        .explicit(MAP, node, false)
        .map(|write| (write.value, write.latch))
}

fn execute(
    world: &mut World,
    assets: &mut Selectable,
    opcode: u8,
    argument: u8,
    operands: &[u32],
) -> io::Result<()> {
    let count = operands.len() as u8;
    let command = DecodedCommand {
        offset: 0,
        header: u32::from(opcode) | (u32::from(count) << 8) | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: count,
        keep_going: false,
        operands: operands.to_vec(),
    };
    let origin = RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 1,
        script: 1,
    };
    world.execute(assets, EngineRequest::from_family(origin, command))
}

/// "RLF_Normal90", NUL padded, as Command 0x47's name words.
const RLF_NORMAL90: [u32; 4] = [0x5f46_4c52, 0x6d72_6f4e, 0x3039_6c61, 0];

#[test]
fn absent_groups_write_nothing() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(0),
        tree: Some(tree()?),
        ..Default::default()
    };
    let mut world = world()?;
    assert!(world.landscape_enable_groups(&mut assets)?.is_none());
    let mut walk = WalkEnable::default();
    world.resolve_landscape_enable(&mut assets, &mut walk, true)?;
    assert!(!world.select_landscape_enable(&mut assets, &mut walk, 0xf)?);
    world.close_landscape_enable(&mut assets, Some(&mut walk))?;
    assert!(world.map.landscape_visibility.ops().is_empty());
    assert!(world.map.object_visibility.writes_for(MAP).is_empty());
    assert!(assets.applies.is_empty());

    assets.present = Some(0b0101);
    let mut groups = groups(&mut world, &mut assets)?;
    world.landscape_enable(&mut assets, &mut groups, 0xf, false)?;
    assert_eq!(ops(&world), [Some(false), None, Some(false), None]);
    Ok(())
}

#[test]
fn an_unprepared_provider_notes_once_and_writes_nothing() -> io::Result<()> {
    let mut assets = Selectable::default();
    let mut world = world()?;
    for _ in 0..2 {
        world.close_landscape_enable(&mut assets, None)?;
    }
    assert!(world.map.landscape_visibility.ops().is_empty());
    let notes = world
        .diagnostics
        .iter()
        .filter(|note| note.code == "session.landscape.enable_unprepared")
        .count();
    assert_eq!(notes, 1);
    Ok(())
}

#[test]
fn a_null_landscape_writes_nothing() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(0xf),
        ..Default::default()
    };
    for null_status in [true, false] {
        let mut world = world()?;
        if null_status {
            world.map.slots = slots(0x2000, SERIAL);
        } else {
            world.map.displayed = None;
        }
        assert!(world.landscape_enable_groups(&mut assets)?.is_none());
        world.close_landscape_enable(&mut assets, None)?;
        assert!(world.map.landscape_visibility.ops().is_empty());
    }
    assert!(assets.applies.is_empty());
    Ok(())
}

#[test]
fn an_attached_group_writes_its_object_like_command_48() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(0b0011),
        tree: Some(tree()?),
        ..Default::default()
    };
    let mut world = world()?;
    let mut groups = groups(&mut world, &mut assets)?;
    world.landscape_enable(&mut assets, &mut groups, 0b01, false)?;
    assert_eq!(written(&world, 0), Some((1.0, false)));
    assert_eq!(written(&world, 1), Some((0.0, true)));
    world.landscape_enable(&mut assets, &mut groups, 0, false)?;
    assert_eq!(written(&world, 0), Some((0.0, true)));
    assert_eq!(ops(&world), [Some(true), Some(true), None, None]);
    Ok(())
}

#[test]
fn an_opened_gated_object_under_a_hidden_parent_keeps_bit_40() -> io::Result<()> {
    let mut parent = VisibilityObject::new(b"WALL", 0, 2);
    parent.stored = 0.0;
    let mut object = VisibilityObject::new(b"RLF_Normal90", 0, 2);
    object.parent = Some(0);
    object.inherits = true;
    object.gated = true;
    let group = VisibilityAttachment {
        kind: 0,
        id: 0x5a,
        authored_hidden: false,
        node: Some(1),
    };
    let tree = Arc::new(VisibilityTree::from_objects(
        vec![parent, object],
        vec![group],
    )?);
    let mut assets = Selectable {
        present: Some(1),
        tree: Some(Arc::clone(&tree)),
        ..Default::default()
    };
    let mut world = world()?;
    let mut groups = groups(&mut world, &mut assets)?;
    world.landscape_enable(&mut assets, &mut groups, 1, false)?;
    assert_eq!(written(&world, 1), Some((1.0, true)));
    let inputs = background::VisibilityInputs::default();
    assert!(tree.hidden_40(1, false, &inputs, &world.map.object_visibility, MAP)?);
    Ok(())
}

#[test]
fn named_hide_then_selection_then_command_48_last_writer_wins() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(1),
        tree: Some(tree()?),
        ..Default::default()
    };
    let mut world = world()?;
    execute(&mut world, &mut assets, 0x47, 0x41, &RLF_NORMAL90)?;
    assert_eq!(written(&world, 0), Some((0.0, true)));
    let mut groups = groups(&mut world, &mut assets)?;
    world.landscape_enable(&mut assets, &mut groups, 1, false)?;
    assert_eq!(written(&world, 0), Some((1.0, false)));
    execute(&mut world, &mut assets, 0x48, 0x80, &[0x5a])?;
    assert_eq!(written(&world, 0), Some((0.0, true)));
    assert_eq!(ops(&world)[0], Some(true));
    Ok(())
}

#[test]
fn the_selection_lasts_until_the_next_writer() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(1),
        ..Default::default()
    };
    let mut world = world()?;
    let mut walk = WalkEnable::default();
    world.resolve_landscape_enable(&mut assets, &mut walk, false)?;
    world.select_landscape_enable(&mut assets, &mut walk, 1)?;
    // A later reader in the walk, such as the next character's Fall query.
    assert!(PreparedFallGround::new(&world, &mut assets).is_err());
    world.close_landscape_enable(&mut assets, Some(&mut walk))?;
    assert!(PreparedFallGround::new(&world, &mut assets).is_err());
    assert_eq!(assets.falls, [Some(false), Some(true)]);
    Ok(())
}

#[test]
fn an_unbound_walk_writes_ops_but_never_calls_the_provider() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(0b1111),
        ..Default::default()
    };
    let mut world = world()?;
    let mut walk = WalkEnable::default();
    world.resolve_landscape_enable(&mut assets, &mut walk, false)?;
    assert!(!world.select_landscape_enable(&mut assets, &mut walk, 0b0110)?);
    assert_eq!(
        ops(&world),
        [Some(true), Some(false), Some(false), Some(true)]
    );
    assert!(assets.applies.is_empty());
    assert_eq!(assets.captures, 0);
    Ok(())
}

#[test]
fn a_change_captures_and_an_unchanged_apply_does_not() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(1),
        answers: vec![true, false],
        ..Default::default()
    };
    let mut world = world()?;
    let mut walk = WalkEnable::default();
    world.resolve_landscape_enable(&mut assets, &mut walk, true)?;
    assert!(world.select_landscape_enable(&mut assets, &mut walk, 1)?);
    assert!(!world.select_landscape_enable(&mut assets, &mut walk, 1)?);
    assert_eq!(assets.captures, 1);
    assert_eq!(assets.applies, [[Some(false), None, None, None]; 2]);
    assert!(world.map.landscape_runtimes.contains_key(&SERIAL));
    Ok(())
}

#[test]
fn a_landscape_change_in_the_walk_stops_the_provider_writes() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(1),
        ..Default::default()
    };
    let mut world = world()?;
    let mut walk = WalkEnable::default();
    world.resolve_landscape_enable(&mut assets, &mut walk, true)?;
    world.select_landscape_enable(&mut assets, &mut walk, 1)?;
    assert_eq!(assets.applies.len(), 1);
    // A reload gives slot 0 a new serial: this walk never selected it.
    world.map.slots = slots(0x40, SERIAL + 1);
    world.close_landscape_enable(&mut assets, Some(&mut walk))?;
    assert_eq!(assets.applies.len(), 1);
    assert_eq!(ops(&world)[0], Some(true));
    Ok(())
}

#[test]
fn the_staged_close_binds_under_the_first_setting_rule() -> io::Result<()> {
    for field in [false, true] {
        let mut assets = Selectable {
            present: Some(1),
            ..Default::default()
        };
        let mut world = world()?;
        world.field_active = field;
        world.close_landscape_enable(&mut assets, None)?;
        assert_eq!(ops(&world)[0], Some(true));
        assert_eq!(assets.applies.len(), usize::from(field));
    }
    Ok(())
}

#[test]
fn close_runs_when_no_character_reached_the_floor_stage() -> io::Result<()> {
    let mut assets = Selectable {
        present: Some(0b0011),
        ..Default::default()
    };
    let mut world = world()?;
    world.run_character_motion_walk(&mut assets, 1.0, None)?;
    assert_eq!(ops(&world), [Some(true), Some(true), None, None]);
    // No first setting ran, so the provider was not refreshed in this walk.
    assert!(assets.applies.is_empty());
    Ok(())
}
