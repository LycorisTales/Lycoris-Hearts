use super::*;
use crate::{
    actors::{ActorId, CreateOutcome},
    animation_colour::{
        ColourControllerTrack, ColourDestination, ColourModelLayout, ColourModelNode,
        ColourObjectId, ControllerChannel,
    },
    animation_driver::ClipAddress,
    checkpoint::WorldState,
    dynamics::NodeChannels,
    message::SpeakerEntry,
    world::PlaybackPolicy,
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;

#[derive(Default)]
struct SignalAssets {
    value: Option<f32>,
    calls: Vec<(ClipAddress, Vec<u8>, f32)>,
}
impl EventAssets for SignalAssets {
    fn animation_signal(
        &mut self,
        address: ClipAddress,
        name: &[u8],
        frame: f32,
    ) -> io::Result<Option<f32>> {
        self.calls.push((address, name.to_vec(), frame));
        Ok(self.value)
    }
}

fn name(value: &[u8]) -> [u8; 16] {
    let mut result = [0; 16];
    result[..value.len()].copy_from_slice(value);
    result
}

fn channel(selector: u8, type_id: i16) -> ControllerChannel {
    ControllerChannel {
        type_id,
        selector,
        axis: 0,
        per_object_flag: 0,
        parameter_kind: 0,
        key_count: 1,
        parameter: Vec::new(),
    }
}

fn fixture(variant: u8, marker: bool, rotation: bool) -> io::Result<(World, ActorId, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(source) = world.actors.create(7, 0, None, 0)? else {
        panic!("speaker");
    };
    world.actors.get_mut(source).unwrap().data_attached = true;
    world
        .actors
        .get_mut(source)
        .unwrap()
        .anim
        .request_frame(47.0);
    let speaker = SpeakerEntry {
        character: 7,
        variant: 0,
    };
    let attachment = world
        .attach_bustup_clone(speaker, 0, variant, None)
        .unwrap();
    let clone = attachment.actor;
    world
        .messages
        .bustup
        .create(0, speaker, 0, variant, Some(attachment));
    let names = [name(b"Bip01"), name(b"BustupBase"), name(b"Other")];
    let local = |position, rotation, scale| NodeChannels {
        position,
        rotation,
        scale,
        pivot: crate::dynamics::IDENTITY,
        runtime_root: false,
    };
    let nodes = [
        local([9., -63., 8.], [0., 0., 0., 1.], [1.; 3]),
        local([3., -11., 5.], [0., 0.6, 0., 0.8], [2., 3., 4.]),
        local([6., 7., 8.], [0., 0., 0., 1.], [1.; 3]),
    ];
    let mut model = ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: names
            .iter()
            .enumerate()
            .map(|(node, &name)| {
                let object = ColourObjectId {
                    tree_offset: 32,
                    node,
                };
                ColourModelNode {
                    source_node_type: 1,
                    source_group_shadow_volume: false,
                    render_flags: 0,
                    name,
                    name_hash: name
                        .iter()
                        .copied()
                        .take_while(|&byte| byte != 0)
                        .map(u32::from)
                        .sum(),
                    object,
                    destination: ColourDestination::Unqualified {
                        category: 0,
                        node_type: 0,
                    },
                }
            })
            .collect(),
    }))?;
    let mut channels = Vec::new();
    if marker {
        channels.push(channel(10, 28));
    }
    if rotation {
        channels.push(channel(1, 3));
    }
    model.bind_tracks(
        &[ColourControllerTrack {
            name: names[1],
            name_hash: 0,
            lookup_name: true,
            channels,
        }],
        false,
    );
    let actor = world.actors.get_mut(clone).unwrap();
    actor.animation.applied.prepare_nodes(&names, &nodes)?;
    actor.animation.colours = Some(model);
    actor.animation.clip = Some(ClipAddress {
        disk: DiskIndex(123),
        set: 1026,
        index: 4,
        slot: 0,
    });
    actor.animation.clone_source = Some(source);
    Ok((world, source, clone))
}

#[test]
fn main_signal_follows_bip01_local_y_at_the_live_source_counter() -> io::Result<()> {
    for signal in [0.98, 0.99, 1.0] {
        let (mut world, source, clone) = fixture(0, true, true)?;
        let source_before = world.actors.get(source).unwrap().clone();
        let before = world.actors.get(clone).unwrap().animation.applied.clone();
        let mut assets = SignalAssets {
            value: Some(signal),
            ..Default::default()
        };
        world.run_bustup_anchors(&mut assets)?;
        let applied = &world.actors.get(clone).unwrap().animation.applied;
        let anchor = applied.point(1).unwrap();
        assert_eq!(
            anchor.position,
            [3., if signal >= 0.99 { -63. } else { -11. }, 5.]
        );
        assert_eq!(anchor.rotation, before.point(1).unwrap().rotation);
        assert_eq!(anchor.scale, [2., 3., 4.]);
        assert_eq!(applied.point(0), before.point(0));
        assert_eq!(applied.point(2), before.point(2));
        assert_eq!(assets.calls.len(), 1);
        assert_eq!(assets.calls[0].1, name(b"BustupBase"));
        assert_eq!(
            assets.calls[0].2, 47.0,
            "clone CharacterAnim has its own unadvanced ring"
        );
        assert_eq!(
            world.actors.get(source).unwrap().animation,
            source_before.animation
        );
        assert_eq!(
            world.actors.get(source).unwrap().placement,
            source_before.placement
        );
    }
    Ok(())
}

#[test]
fn native_anchor_stores_survive_an_absent_later_signal_and_checkpoint() -> io::Result<()> {
    let (mut world, _, clone) = fixture(0, true, true)?;
    let mut assets = SignalAssets {
        value: Some(1.0),
        ..Default::default()
    };
    world.run_bustup_anchors(&mut assets)?;
    let expected = world.actors.get(clone).unwrap().animation.applied.clone();
    let checkpoint = WorldState::capture(&world);
    assets.value = Some(0.0);
    world.run_bustup_anchors(&mut assets)?;
    assert_eq!(world.actors.get(clone).unwrap().animation.applied, expected);
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .animation
        .applied
        .apply_dynamics_node(1, [40.; 3], [0., 0., 0., 1.]);
    checkpoint.restore(&mut world)?;
    world.run_bustup_anchors(&mut assets)?;
    assert_eq!(world.actors.get(clone).unwrap().animation.applied, expected);
    Ok(())
}
