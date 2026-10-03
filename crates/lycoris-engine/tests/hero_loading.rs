use crate::common;

use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::camera_runtime::{
    self as camera, CameraRequest, MoveSourceNode, MoveSourceNodeName,
};
use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::commands::actor_semantics::{
    Call, Effect, FieldValue, HERO_FIELD_ANIMATION_KIND, HeroState, ModellingSelector, Target,
    hero_loading,
};
use lycoris_engine::dynamics::NodeChannels;
use lycoris_engine::particles::tree::Hierarchy;
use lycoris_engine::world::{EventAssets, PlaybackPolicy, World};
use std::{io, sync::Arc};

const IDENTITY_ROTATION: [f32; 4] = [0., 0., 0., 1.];

fn name(text: &str) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    for (slot, byte) in bytes.iter_mut().zip(text.bytes()) {
        *slot = byte;
    }
    bytes
}

/// A runtime root plus one named bone offset from it, the same two-node shape
/// `tests/attached_placement.rs` builds.
fn graph(bone: &str, offset: [f32; 3]) -> Hierarchy {
    (
        vec![name("root"), name(bone)],
        vec![
            NodeChannels {
                position: [0.; 3],
                rotation: IDENTITY_ROTATION,
                scale: [0.; 3],
                pivot: lycoris_engine::dynamics::IDENTITY,
                runtime_root: true,
            },
            NodeChannels {
                position: offset,
                rotation: IDENTITY_ROTATION,
                scale: [1.; 3],
                pivot: lycoris_engine::dynamics::IDENTITY,
                runtime_root: false,
            },
        ],
        vec![None, Some(0)],
        vec![0; 2],
    )
}

#[derive(Default)]
struct Assets {
    tree: Option<Arc<Hierarchy>>,
}

impl EventAssets for Assets {
    fn package_facts(
        &mut self,
        _: DiskIndex,
    ) -> io::Result<Option<lycoris_engine::world::PackageFacts>> {
        Ok(Some(common::no_optional_actor_facts()))
    }

    fn actor_node_tree(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<Hierarchy>>> {
        Ok(self.tree.clone())
    }
}

use common::decoded_command as command;

#[test]
fn hero_loading_creates_and_models_the_current_character() -> io::Result<()> {
    let mutation = hero_loading(
        HeroState {
            live: None,
            handler: false,
            reload_model: false,
            slot_zero_kind: None,
        },
        1,
        1,
    );
    let calls: Vec<&Call> = mutation
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Call(call) => Some(call),
            _ => None,
        })
        .collect();
    let Some(Call::CreateCharacter {
        number,
        variant,
        mask,
    }) = calls.first().copied()
    else {
        return Err(io::Error::other("HeroLoading did not create the hero"));
    };
    assert_eq!((*number, *variant, *mask), (1, 0, 0xFF));
    let Some(Call::LoadModelingData {
        modelling,
        second,
        attach,
        ..
    }) = calls.get(1).copied()
    else {
        return Err(io::Error::other("HeroLoading did not load the model"));
    };
    assert_eq!(*modelling, ModellingSelector::Literal(1));

    assert_eq!((*second, *attach), (1, false));
    let Some(Call::AttachData { no_render, .. }) = calls.get(2).copied() else {
        return Err(io::Error::other("HeroLoading did not attach"));
    };
    assert!(*no_render);

    let bits: Vec<(u8, bool)> = mutation
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Write(write) => match (write.target, write.offset, write.value) {
                (Target::Character(_), 0x0A, FieldValue::Bit { bit, set }) => Some((bit, set)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        bits,
        vec![(1, true), (2, true)],
        "HeroLoading's pass-1 tail sets character+0x0A bits 1 and 2"
    );
    Ok(())
}

#[test]
fn hero_loading_installs_the_field_set_only_when_slot_zero_is_not_kind_one() {
    let live = lycoris_engine::commands::actor_semantics::ActorRef {
        index: 0,
        number: 1,
        variant: 0,
    };
    let base = HeroState {
        live: Some(live),
        handler: true,
        reload_model: false,
        slot_zero_kind: None,
    };

    let mutation = hero_loading(base, 1, 1);
    let installed: Vec<(u8, u16)> = mutation
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Call(Call::LoadAnimationData { slot, set, .. }) => Some((*slot, *set)),
            _ => None,
        })
        .collect();
    assert_eq!(installed, vec![(0, HERO_FIELD_ANIMATION_KIND | 1)]);
    assert_eq!(HERO_FIELD_ANIMATION_KIND | 1, 0x0401);

    let settled = hero_loading(
        HeroState {
            slot_zero_kind: Some(1),
            ..base
        },
        1,
        1,
    );
    assert!(
        !settled
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Call(Call::LoadAnimationData { .. }))),
        "a hero already holding a kind-1 slot-0 set takes's early exit"
    );
}

#[test]
fn world_hero_loading_leaves_the_console_state() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Assets::default();
    world.hero_loading(&mut assets)?;
    let hero = world
        .actors
        .iter()
        .find(|actor| actor.number == 1)
        .ok_or_else(|| io::Error::other("HeroLoading created no hero"))?;

    assert_eq!(hero.modelling_selector, Some(1));
    assert_eq!(hero.animation_slot(0), Some(0x0401));
    assert_eq!(hero.file.map(|file| file.disk.0), Some(1207));
    assert!(hero.data_attached);
    assert!(hero.render.no_render); // USA383104: hidden until field reveal.
    assert!(hero.render.differential_motion);
    assert!(hero.render.hierarchy_transform);
    Ok(())
}

/// The knob is a session-entry reproduction and clearing it restores the cold
/// start, which is what every "before" digest in the evidence was measured on.
#[test]
fn clearing_the_knob_restores_the_cold_start() -> io::Result<()> {
    let policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new(GameBuild::Usa, policy);
    let mut assets = Assets::default();
    world.hero_loading(&mut assets)?;
    assert_eq!(world.actors.iter().count(), 0);
    Ok(())
}

/// Event 407/2's own pair, byte 2452 and byte 2492, exactly as the script
/// carries them: `arg 0x65`/`0x64`, frames 0, offset mode 1, source selector
/// 3, flags word 2 and the four name words `LOOK\0…`.
fn look_command(argument: u8, offset: [f32; 3]) -> DecodedCommand {
    command(
        0x54,
        argument,
        &[
            0.0f32.to_bits(),
            offset[0].to_bits(),
            offset[1].to_bits(),
            offset[2].to_bits(),
            2,
            u32::from_le_bytes(*b"LOOK"),
            0,
            0,
            0,
        ],
    )
}

#[test]
fn selector_three_reads_the_character_and_the_node_name() -> io::Result<()> {
    let mut diagnostics = Vec::new();
    let mut requests =
        camera::decode_camera_command(&look_command(0x64, [100.0, 10.0, -50.0]), &mut diagnostics)?;
    let request = requests.remove(0);
    let CameraRequest::MoveCamera {
        source,
        offset_mode,
        offset,
        destination,
        node,
        frames,
        ..
    } = request
    else {
        return Err(io::Error::other("opcode 0x54 did not decode into a move"));
    };
    assert_eq!(source.0, 3);
    assert_eq!(offset_mode, 1);
    assert_eq!(offset, Some([100.0, 10.0, -50.0]));
    assert_eq!(frames, 0);
    assert_eq!(destination, None, "the session resolves the node");
    assert_eq!(
        node,
        Some(MoveSourceNode {
            character: None,

            name: MoveSourceNodeName::Operand(name("LOOK")),
        })
    );
    assert!(
        diagnostics.is_empty(),
        "selector 3 is transcribed, not reported: {diagnostics:?}"
    );
    Ok(())
}

#[test]
fn the_console_closeup_is_the_look_node_plus_the_scripts_offsets() {
    // `[node+0x9C]/[+0xAC]/[+0xBC]` implied by the console's own two poses.
    let look = [2648.0f32, -717.0, -3774.0];
    let camera = [look[0] + 100.0, look[1] + 10.0, look[2] + -50.0];
    let target = [look[0] + 0.0, look[1] + 5.0, look[2] + 0.0];
    assert_eq!(camera, [2748.0, -707.0, -3824.0]);
    assert_eq!(target, [2648.0, -712.0, -3774.0]);
}

/// The whole path through `World`: a live character with a `LOOK` bone, the
/// script's own command, and the destination the resolver poses.
#[test]
fn world_resolves_selector_three_against_a_live_characters_node() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Assets {
        // The console's character 69 stands at `(2639, -587, -3775)` and its
        // `LOOK` node sits at `(2648, -717, -3774)`.
        tree: Some(Arc::new(graph("LOOK", [9.0, -130.0, 1.0]))),
    };
    world.hero_loading(&mut assets)?;
    let hero = world
        .actors
        .iter()
        .find(|actor| actor.number == 1)
        .map(|actor| actor.id)
        .ok_or_else(|| io::Error::other("no hero"))?;
    if let Some(actor) = world.actors.get_mut(hero) {
        actor.set_local_position(lycoris_engine::placement::Vector3::new(
            2639.0, -587.0, -3775.0,
        ));
        actor.render.no_render = false;
    }
    world.run_actors(&mut assets, 1.0)?;
    let mut diagnostics = Vec::new();
    let mut requests =
        camera::decode_camera_command(&look_command(0x64, [100.0, 10.0, -50.0]), &mut diagnostics)?;
    let mut request = requests.remove(0);
    world.slot_defaults = (1, 0);
    world.resolve_camera_node(&mut assets, &mut request)?;
    let CameraRequest::MoveCamera { destination, .. } = request else {
        return Err(io::Error::other("not a move"));
    };
    let destination = destination.ok_or_else(|| io::Error::other("the node did not resolve"))?;
    for (lane, expected) in [2648.0f32, -717.0, -3774.0].into_iter().enumerate() {
        assert!(
            (destination[lane] - expected).abs() < 1e-3,
            "lane {lane}: {} != {expected}",
            destination[lane]
        );
    }
    Ok(())
}
