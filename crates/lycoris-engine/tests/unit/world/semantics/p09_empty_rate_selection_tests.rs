use super::*;
use crate::{
    actors::CreateOutcome, auto_rate_named::AutoRateModelLayout,
    commands::actor_requests::AutoRateChannel, world::PlaybackPolicy,
};
use std::sync::Arc;
struct EmptyLayout {
    asked: usize,
}
impl EventAssets for EmptyLayout {
    fn actor_auto_rate_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<AutoRateModelLayout>>> {
        self.asked += 1;
        Ok(Some(Arc::new(AutoRateModelLayout { nodes: Vec::new() })))
    }
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
        panic!("an empty native selection never addresses a renderer")
    }
}
#[test]
fn empty_and_inverse_empty_rate_selections_need_no_renderer_owner() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    let mut assets = EmptyLayout { asked: 0 };
    for channel in [
        AutoRateChannel::ColorRate,
        AutoRateChannel::Transparent,
        AutoRateChannel::PaletteMorph,
    ] {
        let selected = world.auto_rate_object_targets(
            &mut assets,
            &[id],
            &actor_semantics::NodeName::None,
            0x0400_0000,
            channel,
        )?;
        assert_eq!(selected, vec![(id, Some(Vec::new()))]);
    }
    assert_eq!(
        assets.asked, 0,
        "empty inverse prefix is already a native no-op"
    );
    for channel in [
        AutoRateChannel::ColorRate,
        AutoRateChannel::Transparent,
        AutoRateChannel::PaletteMorph,
    ] {
        let selected = world.auto_rate_object_targets(
            &mut assets,
            &[id],
            &actor_semantics::NodeName::None,
            0,
            channel,
        )?;
        assert_eq!(selected, vec![(id, Some(Vec::new()))]);
    }
    assert_eq!(assets.asked, 3);
    assert!(world.actors.get(id).unwrap().animation.colours.is_none());
    Ok(())
}
