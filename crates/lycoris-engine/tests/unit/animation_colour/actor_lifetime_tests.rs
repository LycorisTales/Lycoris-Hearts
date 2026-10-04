use super::*;
use crate::{
    animation_driver::AnimationDriver,
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::{DiskIndex, GameBuild};
struct Assets {
    layout: Arc<ColourModelLayout>,
    asks: usize,
}
impl EventAssets for Assets {
    fn actor_colour_layout(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<ColourModelLayout>>> {
        self.asks += 1;
        Ok(Some(self.layout.clone()))
    }
}
#[test]
fn actor_colour_owner_restores_and_same_layout_replacement_starts_fresh() -> io::Result<()> {
    let mut name = [0; TRACK_NAME_BYTES];
    name[..4].copy_from_slice(b"mesh");
    let object = ColourObjectId {
        tree_offset: 32,
        node: 3,
    };
    let mut assets = Assets {
        layout: Arc::new(ColourModelLayout {
            nodes: vec![ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name_hash: 429,
                name,
                object,
                destination: ColourDestination::Mesh(object),
            }],
        }),
        asks: 0,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .actors
        .create(7, 0, crate::placement::character_file(7, GameBuild::Usa), 0)?;
    let id = world.actors.find(7, 0).unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    let empty_bytes = WorldState::capture(&world).retained_bytes();
    AnimationDriver::prepare_colour_model(&mut world.actors, &mut assets, id)?;
    AnimationDriver::prepare_colour_model(&mut world.actors, &mut assets, id)?;
    assert_eq!(
        assets.asks, 1,
        "immutable model metadata is not fetched each Run"
    );
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"mesh");
    let row = pose.row_mut(0).unwrap();
    row.colour_rate = [0.2, 0.3, 0.4, 0.5];
    row.colour_rate_written = true;
    row.colour_rate_lanes = 15;
    let owner = world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .colours
        .as_mut()
        .unwrap();
    let targets = owner.values.bind_controller(&pose, &mut owner.name_cursor);
    owner.values.apply_bound(&pose, &targets, |_| false);
    let digest = world.seeded_digest("fixture".into());
    let saved = WorldState::capture(&world);
    assert!(saved.retained_bytes() > empty_bytes);
    world.actors.get_mut(id).unwrap().invalidate_model_facts();
    assert!(world.actors.get(id).unwrap().animation.colours.is_none());
    AnimationDriver::prepare_colour_model(&mut world.actors, &mut assets, id)?;
    assert_eq!(assets.asks, 2);
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .values
            .renderers()[0]
            .value,
        [1.0; 4]
    );
    assert_ne!(world.seeded_digest("fixture".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("fixture".into()), digest);
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .colours
            .as_ref()
            .unwrap()
            .values
            .renderers()[0]
            .value,
        [0.2, 0.3, 0.4, 0.5]
    );
    AnimationDriver::prepare_colour_model(&mut world.actors, &mut assets, id)?;
    assert_eq!(
        assets.asks, 2,
        "restoration retains the exact prepared owner"
    );
    Ok(())
}
