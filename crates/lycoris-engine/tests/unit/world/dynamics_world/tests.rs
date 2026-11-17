use super::*;
use crate::{
    actors::CreateOutcome,
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    dynamics::tables::{ColliderKind, ColliderSpec, WorldNode},
    placement::CharacterFile,
    world::{MapResource, PlaybackPolicy},
};
use lycoris_core::GameBuild;
use std::collections::BTreeMap;

#[derive(Clone)]
enum Answer {
    Nodes(Arc<WorldNodes>),
    Blocked,
    Broken,
}

#[derive(Default)]
struct Assets {
    maps: BTreeMap<u32, Answer>,
    model: Option<Arc<WorldNodes>>,
    asked: Vec<u32>,
    models_asked: usize,
}

impl EventAssets for Assets {
    fn map_dynamics_world(&mut self, map: u32) -> io::Result<Option<Arc<WorldNodes>>> {
        self.asked.push(map);
        match self.maps.get(&map) {
            Some(Answer::Nodes(nodes)) => Ok(Some(Arc::clone(nodes))),
            Some(Answer::Blocked) => Err(io::Error::new(io::ErrorKind::WouldBlock, "unprepared")),
            Some(Answer::Broken) => Err(io::Error::new(io::ErrorKind::InvalidData, "bad tables")),
            None => Ok(None),
        }
    }

    fn actor_dynamics_world(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<WorldNodes>>> {
        self.models_asked += 1;
        Ok(self.model.clone())
    }
}

fn nodes(collisions: u32) -> Answer {
    Answer::Nodes(Arc::new(WorldNodes {
        collisions: (0..collisions)
            .map(|node| WorldNode {
                spec: ColliderSpec {
                    node,
                    kind: ColliderKind::Sphere { radius: 1.0 },
                    friction: 0.0,
                },
                name: [0; 16],
            })
            .collect(),
        constraints: Vec::new(),
    }))
}

fn held(map: u32, status: u16) -> BackgroundSlot<MapResource> {
    BackgroundSlot {
        map: map as u16,
        status,
        flags: 0,
        resource: Some(MapResource {
            map,
            serial: u64::from(map),
            disk: None,
        }),
    }
}

fn empty() -> BackgroundSlot<MapResource> {
    BackgroundSlot {
        map: 0,
        status: 0,
        flags: 0,
        resource: None,
    }
}

fn place(world: &mut World, slots: [BackgroundSlot<MapResource>; 4], displayed: Option<u32>) {
    world.map.slots = BackgroundSlots::from_slots(slots);
    world.map.displayed = displayed;
}

/// The collision list as (map, ordinal); a hole is None.
fn collisions(world: &World) -> Vec<Option<(u32, u16)>> {
    world
        .dynamics_world
        .lists
        .collisions
        .iter()
        .map(|slot| {
            slot.and_then(|entry| match entry.tree {
                WorldTree::Map(map) => Some((map, entry.ordinal)),
                WorldTree::Actor { .. } => None,
            })
        })
        .collect()
}

fn world() -> World {
    World::new(GameBuild::Usa, PlaybackPolicy::default())
}

/// Notes about a tree whose world-list nodes could not be read.
fn noted(world: &World) -> usize {
    world
        .diagnostics()
        .iter()
        .filter(|event| event.code == "session.dynamics.world_tree")
        .count()
}

/// Map 10 displayed in slot 0 and map 20 staged in slot 2.
fn displayed_and_staged() -> (World, Assets) {
    let mut world = world();
    let mut assets = Assets::default();
    assets.maps.insert(10, nodes(1));
    assets.maps.insert(20, nodes(2));
    place(
        &mut world,
        [held(10, 1), empty(), held(20, 0x40), empty()],
        Some(10),
    );
    world.dynamics_world_stage(&mut assets);
    (world, assets)
}

#[test]
fn a_staged_slot_registers_its_tree_before_display() {
    let mut world = world();
    let mut assets = Assets::default();
    assets.maps.insert(20, nodes(2));
    place(
        &mut world,
        [empty(), empty(), held(20, 0x40), empty()],
        None,
    );
    world.dynamics_world_stage(&mut assets);
    assert!(world.dynamics_world.lists.holds(WorldTree::Map(20)));
    assert_eq!(collisions(&world), [Some((20, 0)), Some((20, 1))]);
}

#[test]
fn a_swap_keeps_the_lists_in_place() {
    let (mut world, mut assets) = displayed_and_staged();
    let before = world.dynamics_world.clone();
    assert_eq!(
        collisions(&world),
        [Some((10, 0)), Some((20, 0)), Some((20, 1))]
    );
    place(
        &mut world,
        [held(20, 1), empty(), held(10, 0x40), empty()],
        Some(20),
    );
    world.dynamics_world_stage(&mut assets);
    assert_eq!(world.dynamics_world, before);
    assert_eq!(assets.asked, [10, 20], "a held tree is never asked again");
}

#[test]
fn deleting_the_slot_retires_the_tree() {
    let (mut world, mut assets) = displayed_and_staged();
    // The picture still names map 10, but no slot holds its tree.
    place(
        &mut world,
        [empty(), empty(), held(20, 0x40), empty()],
        Some(10),
    );
    world.dynamics_world_stage(&mut assets);
    assert!(!world.dynamics_world.lists.holds(WorldTree::Map(10)));
    assert_eq!(collisions(&world), [None, Some((20, 0)), Some((20, 1))]);
    place(&mut world, [empty(), empty(), empty(), empty()], None);
    world.dynamics_world_stage(&mut assets);
    assert!(world.dynamics_world.lists.collisions.is_empty());
    assert!(world.dynamics_world.lists.trees.is_empty());
}

#[test]
fn an_unprepared_map_is_retried_without_failing_the_stage() {
    let mut world = world();
    let mut assets = Assets::default();
    assets.maps.insert(10, Answer::Blocked);
    place(
        &mut world,
        [held(10, 1), empty(), empty(), empty()],
        Some(10),
    );
    world.dynamics_world_stage(&mut assets);
    assert!(!world.dynamics_world.lists.holds(WorldTree::Map(10)));
    assert_eq!(noted(&world), 0);
    assets.maps.insert(10, nodes(1));
    world.dynamics_world_stage(&mut assets);
    world.dynamics_world_stage(&mut assets);
    assert_eq!(collisions(&world), [Some((10, 0))]);
    assert_eq!(assets.asked, [10, 10]);
}

#[test]
fn a_failing_tree_registers_nothing_and_is_not_asked_again() {
    let mut world = world();
    let mut assets = Assets::default();
    assets.maps.insert(10, Answer::Broken);
    place(
        &mut world,
        [held(10, 1), empty(), empty(), empty()],
        Some(10),
    );
    world.dynamics_world_stage(&mut assets);
    world.dynamics_world_stage(&mut assets);
    assert!(world.dynamics_world.lists.holds(WorldTree::Map(10)));
    assert!(world.dynamics_world.lists.collisions.is_empty());
    assert_eq!(assets.asked, [10]);
    assert_eq!(noted(&world), 1);
}

#[test]
fn an_attached_actor_registers_and_detaching_retires_it() -> io::Result<()> {
    let mut world = world();
    let mut assets = Assets::default();
    let Answer::Nodes(model) = nodes(3) else {
        unreachable!()
    };
    assets.model = Some(model);
    let file = CharacterFile {
        entity: 7,
        disk: DiskIndex(900),
        group: 0,
        category: lycoris_formats::catalog::Category::Character,
        id_in_category: 0,
    };
    let CreateOutcome::Created(id) = world.actors.create(7, 0, Some(file), 0)? else {
        unreachable!()
    };
    world.dynamics_world_stage(&mut assets);
    assert_eq!(assets.models_asked, 0, "an unattached model has no tree");

    world.actors.get_mut(id).unwrap().data_attached = true;
    world.dynamics_world_stage(&mut assets);
    world.dynamics_world_stage(&mut assets);
    let tree = WorldTree::Actor {
        id,
        disk: 900,
        selector: world.actors.get(id).unwrap().modelling_selector,
    };
    assert!(world.dynamics_world.lists.holds(tree));
    assert_eq!(world.dynamics_world.lists.collisions.len(), 3);
    assert_eq!(assets.models_asked, 1);

    world.actors.get_mut(id).unwrap().data_attached = false;
    world.dynamics_world_stage(&mut assets);
    assert!(!world.dynamics_world.lists.holds(tree));
    assert!(world.dynamics_world.lists.collisions.is_empty());
    Ok(())
}

#[test]
fn world_lists_round_trip_through_a_checkpoint() -> io::Result<()> {
    let (mut world, mut assets) = displayed_and_staged();
    let saved = WorldState::capture(&world);
    let before = world.dynamics_world.clone();
    place(&mut world, [empty(), empty(), empty(), empty()], None);
    world.dynamics_world_stage(&mut assets);
    assert_ne!(world.dynamics_world, before);
    saved.restore(&mut world)?;
    assert_eq!(world.dynamics_world, before);
    Ok(())
}
