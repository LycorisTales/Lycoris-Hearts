use super::*;
use crate::{
    actors::CreateOutcome,
    world::{EventAssets, PlaybackPolicy, World},
};
use std::sync::Arc;
struct Source {
    retained: Arc<[u8]>,
    reads: usize,
}
impl EventAssets for Source {
    fn animation_set_source(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: u32,
    ) -> io::Result<Option<Arc<[u8]>>> {
        panic!("shared attachment must not reacquire slot source")
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        _: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        panic!("shared subanimation must use retained source")
    }
    fn retained_clip_facts(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
        _: f32,
        _: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        assert!(Arc::ptr_eq(&source, &self.retained));
        assert_eq!((address.slot, address.index, address.set), (7, 1, 0x1801));
        self.reads += 1;
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 10.,
                ..Default::default()
            },
            ..Default::default()
        }))
    }
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
        Ok(Some(Arc::new(crate::animation_colour::ColourModelLayout {
            nodes: vec![],
        })))
    }
    fn retained_animation_controller_flags(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        assert!(Arc::ptr_eq(&source, &self.retained));
        assert_eq!((address.slot, address.index, address.set), (7, 1, 0x1801));
        // Synthetic empty-track FAS has neither source controller flag.
        Ok(Some([0, 0]))
    }
    fn retained_animation_binding_tracks(
        &mut self,
        _: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
        Ok(Some(vec![]))
    }
}
fn fixture(present: bool) -> io::Result<(World, ActorId, Source)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(3001, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(3001, 0, file, 0)? else {
        unreachable!()
    };
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&3u32.to_le_bytes());
    for offset in [u32::MAX, u32::MAX, if present { 0 } else { u32::MAX }] {
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    bytes.extend_from_slice(b"FAS\0");
    let retained: Arc<[u8]> = bytes.into();
    let actor = world.actors.get_mut(id).unwrap();
    actor.shared_model_load = Some(0);
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.modelling_selector = Some(1);
    actor.set_animation_slot(7, 0x1801);
    actor.animation.loaded_sources[7] = Some(retained.clone());
    Ok((world, id, Source { retained, reads: 0 }))
}
#[test]
fn shared_attach_sub_tail_uses_retained_member_and_never_late_reinstalls() -> io::Result<()> {
    for present in [false, true] {
        let (mut world, id, mut source) = fixture(present)?;
        world.animation.attach_shared_model_sub_animation(
            &mut world.actors,
            &mut source,
            id,
            true,
        )?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.sub.running().is_some(), present);
        if let Some(block) = actor.animation.sub.running() {
            assert_eq!(
                (block.index, block.slot, block.behaviour, block.repeats),
                (1, 7, 0, -1)
            );
            assert_eq!(
                (
                    block.start_frame,
                    block.end_frame,
                    block.play_speed,
                    block.blend
                ),
                (0., 10., 1., 0.)
            );
        }
        assert_eq!(source.reads, usize::from(present));
        // Even clearing the old edge marker must not reactivate legacy
        // provider admission for a source-owned actor.
        world.actors.get_mut(id).unwrap().animation.sub_attached_for = None;
        world
            .animation
            .attach_sub_animation(&mut world.actors, &mut source, id)?;
        assert_eq!(source.reads, usize::from(present));
        assert!(Arc::ptr_eq(
            world.actors.get(id).unwrap().animation.loaded_sources[7]
                .as_ref()
                .unwrap(),
            &source.retained
        ));
    }
    Ok(())
}
#[test]
fn shared_attach_sub_tail_respects_failed_attachment_kind_and_clone_gates() -> io::Result<()> {
    for (attached, kind, clone) in [(false, 6, false), (true, 5, false), (true, 6, true)] {
        let (mut world, id, mut source) = fixture(true)?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.set_animation_slot(7, (kind << 10) | 1);
        if clone {
            actor.animation.clone_source = Some(id);
        }
        world.animation.attach_shared_model_sub_animation(
            &mut world.actors,
            &mut source,
            id,
            attached,
        )?;
        assert_eq!(source.reads, 0);
        assert!(
            world
                .actors
                .get(id)
                .unwrap()
                .animation
                .sub
                .running()
                .is_none()
        );
    }
    let (mut world, id, mut source) = fixture(true)?;
    world.actors.get_mut(id).unwrap().animation.loaded_sources[7] = None;
    assert!(
        world
            .animation
            .attach_shared_model_sub_animation(&mut world.actors, &mut source, id, true)
            .is_err()
    );
    Ok(())
}
