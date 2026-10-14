use super::*;
use crate::{
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    world::PlaybackPolicy,
};

#[derive(Default)]
struct Terrain {
    selected: Option<MapResource>,
    value: f32,
}
impl EventAssets for Terrain {
    fn select_field_landscape(
        &mut self,
        resource: MapResource,
        saved: Option<&Runtime>,
    ) -> io::Result<()> {
        if self.selected != Some(resource) {
            self.value = saved.map_or(0.0, |s| s.groups[0].origin[1]);
            self.selected = Some(resource);
        }
        Ok(())
    }
    fn capture_field_landscape(&mut self, out: &mut Runtime) -> io::Result<bool> {
        out.groups = vec![Group {
            flags: 0,
            origin: [0.0, self.value, 0.0],
        }];
        Ok(true)
    }
}
fn attach(world: &mut World, resource: MapResource) {
    world.map.displayed = Some(resource.map);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|slot| BackgroundSlot {
        map: if slot == 0 { resource.map as u16 } else { 0 },
        status: if slot == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (slot == 0).then_some(resource),
    }));
}
#[test]
fn terrain_restore_is_exact_before_the_next_refresh_and_separates_same_map_owners() -> io::Result<()>
{
    let a = MapResource {
        map: 328,
        serial: 1,
        disk: None,
    };
    let b = MapResource { serial: 2, ..a };
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let mut terrain = Terrain::default();
    attach(&mut world, a);
    world.bind_field_landscape(&mut terrain)?;
    terrain.value = 37.0;
    world.capture_field_landscape(&mut terrain)?;
    let checkpoint = WorldState::capture(&world);
    let saved_digest = digest(&world.map.landscape_runtimes);
    // A raw replacement of the same map is not attached terrain yet. It
    // must neither bind an empty runtime nor borrow the old scene's state.
    attach(&mut world, b);
    let mut raw = world.map.slots.slots().clone();
    raw[0].status = 4;
    world.map.slots = BackgroundSlots::from_slots(raw);
    world.bind_field_landscape(&mut terrain)?;
    world.capture_field_landscape(&mut terrain)?;
    assert_eq!(terrain.selected, Some(a));
    assert_eq!(terrain.value, 37.0);
    assert!(!world.map.landscape_runtimes.contains_key(&b.serial));
    // A different serial for the same bytes starts from authored state.
    attach(&mut world, b);
    world.bind_field_landscape(&mut terrain)?;
    assert_eq!(terrain.value, 0.0);
    terrain.value = -81.0;
    world.capture_field_landscape(&mut terrain)?;
    attach(&mut world, a);
    world.bind_field_landscape(&mut terrain)?;
    assert_eq!(terrain.value, 37.0);
    for cold in [false, true] {
        if cold {
            terrain = Terrain::default();
        } else {
            terrain.selected = None;
            terrain.value = 999.0;
        }
        checkpoint.restore(&mut world)?;
        // No floor evaluation, clock advance or Run has occurred.
        world.bind_field_landscape(&mut terrain)?;
        assert_eq!(terrain.value, 37.0);
        assert_eq!(digest(&world.map.landscape_runtimes), saved_digest);
    }
    world.map.landscape_runtimes.clear();
    terrain.selected = None;
    world.bind_field_landscape(&mut terrain)?;
    assert_eq!(
        terrain.value, 0.0,
        "tick-zero restore has no borrowed future state"
    );
    Ok(())
}
