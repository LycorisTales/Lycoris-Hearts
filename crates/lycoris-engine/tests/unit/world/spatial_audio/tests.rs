use super::*;

#[test]
fn spatial_inverse_square_and_speaker_sector() -> io::Result<()> {
    let speakers = crate::game_state::DEFAULT_SPEAKER_ANGLES;
    let near = stereo_volume(1, [0.0, 0.0, 1500.0], 500.0, 1000.0, speakers)?;
    let far = stereo_volume(1, [0.0, 0.0, 10500.0], 500.0, 1000.0, speakers)?;
    assert_eq!((near.left, near.right), (11584, 11584));
    assert_eq!((far.left, far.right), (115, 115));
    let source = [-707.1068, 0.0, 1207.1068];
    let left = stereo_volume(2, source, 500.0, 1000.0, speakers)?;
    assert!(left.right.abs() < 2);
    assert!(left.left.abs() > 16380);
    // Speaker Settings: a front left speaker moved to 30 degrees from
    // straight ahead puts the same source past it, between it and the rear.
    let mut moved = speakers;
    moved[1] = 120f32.to_radians();
    let moved = stereo_volume(2, source, 500.0, 1000.0, moved)?;
    assert_ne!((moved.left, moved.right), (left.left, left.right));
    Ok(())
}

#[test]
fn positional_foot_source_uses_the_existing_listener_and_survives_checkpoint() -> io::Result<()> {
    use crate::{actors::ActorId, world::PlaybackPolicy};
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.audio.spatial.listener = 5;
    world.audio.spatial.direct = [100f32.to_bits(), 0, 0];
    let volume = world
        .position_sound_volume([100., 0., 10500.], 42)?
        .unwrap();
    assert_eq!((volume.left, volume.right), (115, 115));
    world.audio.spatial.sources.push(Some(Source {
        map: 14,
        actor: Some(ActorId {
            index: 3,
            generation: 7,
        }),
        name: *b"FootBox_L1\0\0\0\0\0\0",
        root: false,
        key: 0x4000_0000,
        volume,
        expires: u64::MAX,
        voice: false,
    }));
    let snapshot = crate::checkpoint::WorldState::capture(&world);
    let before = world.audio.spatial.clone();
    world.audio.spatial.stop(0x4000_0000, 0x7000_0000, 0, 20);
    assert_ne!(world.audio.spatial, before);
    snapshot.restore(&mut world)?;
    assert_eq!(world.audio.spatial, before);
    Ok(())
}

/// Command 0x79: modes 6/7 keep the listener but still store the 0x20
/// offset/radius; a 0x40 map-object listener captures for one Run and then
/// holds that pose.
#[test]
fn listener_modes_keep_or_capture_like_command79() -> io::Result<()> {
    use crate::world::PlaybackPolicy;
    struct Assets;
    impl EventAssets for Assets {}
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let command = |argument: u8, operands: Vec<u32>| DecodedCommand {
        offset: 0,
        header: (u32::from(argument) << 16) | 0x79,
        opcode: 0x79,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands,
    };
    let offset = command(0x26, vec![7f32.to_bits(), 9f32.to_bits()]);
    assert!(world.spatial_listener_command(&offset, None)?);
    assert_eq!(world.audio.spatial.listener, 4);
    assert_eq!(world.audio.spatial.capture, None);
    assert_eq!(world.audio.spatial.offset, 7f32.to_bits());
    assert_eq!(world.audio.spatial.radius, 9f32.to_bits());

    let name = u32::from_le_bytes(*b"Obj\0");
    let map_object = command(0x4b, vec![name, 0, 0, 0]);
    assert!(world.spatial_listener_command(&map_object, None)?);
    assert_eq!(world.audio.spatial.listener, 3);
    let capture = world.audio.spatial.capture.unwrap();
    assert_eq!(capture.target, CaptureTarget::Map);
    assert_eq!(&capture.name[..4], b"Obj\0");
    assert!(!capture.indefinite);
    // No displayed map: Capture_sub fails, so the unit pose is captured.
    world.capture_sound_listener(&mut Assets)?;
    assert_eq!(world.audio.spatial.pose, UNIT_POSE);
    assert!(f32::from_bits(world.audio.spatial.capture.unwrap().life) <= 0.0);
    Ok(())
}

#[test]
fn surround_voice_tokens_name_their_speaker_and_no_other_source() {
    use crate::{
        actors::ActorId,
        world::audio::{voice_pan_row, voice_pan_token},
    };
    let token = voice_pan_token(3, 10_101_001);
    assert_eq!(voice_pan_row(token), Some(3));
    assert_eq!(token as u32, 10_101_001, "the alias stays in the low word");
    // Footstep tokens (bit 63) and plain script request serials never read
    // as a page voice, so no other spatial source is ever re-aimed as one.
    assert_eq!(
        voice_pan_row(super::footstep_token(
            ActorId {
                index: 3,
                generation: 7
            },
            1
        )),
        None
    );
    assert_eq!(voice_pan_row(42), None);
}

const TREE_MAP: u32 = 23;

/// A provider holding one map's tree that counts animation input reads.
struct TreeAssets {
    tree: std::sync::Arc<crate::background::VisibilityTree>,
    inputs: usize,
}

impl EventAssets for TreeAssets {
    fn background_visibility_tree(
        &mut self,
        map: u32,
    ) -> io::Result<Option<std::sync::Arc<crate::background::VisibilityTree>>> {
        Ok((map == TREE_MAP).then(|| std::sync::Arc::clone(&self.tree)))
    }

    fn background_node_inputs(
        &mut self,
        _map: u32,
        _frame: Option<f32>,
        _day: f32,
        _objects: &[crate::world::map_object_animation::Frame],
        _state: &mut crate::world::BackgroundPoseState,
    ) -> io::Result<Option<crate::background::VisibilityInputs>> {
        self.inputs += 1;
        Ok(None)
    }
}

/// An ungated object and a gated mesh.
fn sound_tree() -> io::Result<std::sync::Arc<crate::background::VisibilityTree>> {
    use crate::background::{VisibilityObject, VisibilityTree};
    let mut torch = VisibilityObject::new(b"Torch", 0, 1);
    torch.gated = true;
    torch.renderer = true;
    let tree = VisibilityTree::from_objects(
        vec![VisibilityObject::new(b"Fire", 0, 2), torch],
        Vec::new(),
    )?;
    Ok(std::sync::Arc::new(tree))
}

/// Slot 0 attached with the tree's map and its background owner.
fn attached_world() -> World {
    use crate::background::{BackgroundSlot, BackgroundSlots};
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    let resource = crate::world::MapResource {
        map: TREE_MAP,
        serial: 4,
        disk: None,
    };
    let empty = || BackgroundSlot {
        map: 0,
        status: 0,
        flags: 0,
        resource: None,
    };
    world.map.slots = BackgroundSlots::from_slots([
        BackgroundSlot {
            map: TREE_MAP as u16,
            status: 0x40,
            flags: 0,
            resource: Some(resource),
        },
        empty(),
        empty(),
        empty(),
    ]);
    world.map.background_globals.insert(
        resource.serial,
        crate::world::background_global::BackgroundGlobalOwner {
            resource,
            rbad: None,
            phase_offset: 0.0,
        },
    );
    world
}

fn object(name: &[u8]) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..name.len()].copy_from_slice(name);
    bytes
}

#[test]
fn a_hidden_background_object_mutes_its_bound_sound() -> io::Result<()> {
    let mut assets = TreeAssets {
        tree: sound_tree()?,
        inputs: 0,
    };
    let mut world = attached_world();
    let fire = object(b"Fire");
    assert!(!world.background_sound_object_hidden(&mut assets, TREE_MAP, &fire)?);
    // A named hide left the object's bit 0x40.
    world
        .map
        .object_visibility
        .record(TREE_MAP, 0, false, 0.0, true)?;
    assert!(world.background_sound_object_hidden(&mut assets, TREE_MAP, &fire)?);
    // A name the tree lacks is not muted by it.
    let smoke = object(b"Smoke");
    assert!(!world.background_sound_object_hidden(&mut assets, TREE_MAP, &smoke)?);
    // The slot's no-render flag mutes every displayed object.
    let torch = object(b"Torch");
    assert!(!world.background_sound_object_hidden(&mut assets, TREE_MAP, &torch)?);
    world.map.visibility.set_display(0, false);
    assert!(world.background_sound_object_hidden(&mut assets, TREE_MAP, &torch)?);
    Ok(())
}

/// A LOD group at node 1 whose levels are the near and far members.
fn lod_tree() -> io::Result<std::sync::Arc<crate::background::VisibilityTree>> {
    use crate::{
        background::{VisibilityObject, VisibilityTree},
        lod::LodGroup,
    };
    let group = LodGroup {
        node_index: 1,
        point: [0.0, 0.0, 1000.0],
        ranges: vec![(0.5, 1.0), (0.0, 0.5)],
        levels: vec![vec![2], vec![3]],
        never_shown: Vec::new(),
    };
    let objects = vec![
        VisibilityObject::new(b"Fire", 0, 2),
        VisibilityObject::new(b"Group", 1, 7),
        VisibilityObject::new(b"Near", 0, 8),
        VisibilityObject::new(b"Far", 0, 8),
    ];
    let tree = VisibilityTree::from_objects(objects, Vec::new())?.with_lod_groups(vec![group])?;
    Ok(std::sync::Arc::new(tree))
}

#[test]
fn a_sound_on_an_unselected_lod_member_is_muted() -> io::Result<()> {
    let mut assets = TreeAssets {
        tree: lod_tree()?,
        inputs: 0,
    };
    let mut world = attached_world();
    world.map.displayed = Some(TREE_MAP);
    let near = object(b"Near");
    let far = object(b"Far");
    // The tree hides every member from its creation, before any LOD Run.
    assert!(world.background_sound_object_hidden(&mut assets, TREE_MAP, &near)?);
    assert!(world.background_sound_object_hidden(&mut assets, TREE_MAP, &far)?);
    assert!(!world.background_sound_object_hidden(&mut assets, TREE_MAP, &object(b"Fire"))?);
    // Without a camera the members keep their bits.
    world.run_lod_groups(&mut assets);
    assert!(world.background_sound_object_hidden(&mut assets, TREE_MAP, &near)?);
    // Depth 1000 shows the near level.
    world.camera_system.frame = Some(crate::camera_runtime::CameraFrame {
        world: crate::dynamics::IDENTITY,
        eye: [0.0; 3],
        target: [0.0; 3],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [0.0; 4],
        viewport_2a0: [0.0; 4],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 1.0,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        near_z: 10.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    });
    world.run_lod_groups(&mut assets);
    assert!(!world.background_sound_object_hidden(&mut assets, TREE_MAP, &near)?);
    assert!(world.background_sound_object_hidden(&mut assets, TREE_MAP, &far)?);
    Ok(())
}

#[test]
fn an_ungated_object_reads_no_animation_inputs() -> io::Result<()> {
    let mut assets = TreeAssets {
        tree: sound_tree()?,
        inputs: 0,
    };
    let world = attached_world();
    world.background_sound_object_hidden(&mut assets, TREE_MAP, &object(b"Fire"))?;
    assert_eq!(assets.inputs, 0);
    world.background_sound_object_hidden(&mut assets, TREE_MAP, &object(b"Torch"))?;
    assert_eq!(assets.inputs, 1);
    Ok(())
}

#[test]
fn voice_source_uses_the_late_speaker_position_without_advancing_listener_again() -> io::Result<()>
{
    let mut seed = crate::game_state::SessionSeed::blank(
        lycoris_core::GameBuild::Debug,
        "moving speaker".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_sound_output(2);
    let mut world = World::new(lycoris_core::GameBuild::Debug, Default::default());
    world.install_session_seed(ready.clone());
    let mut assets = crate::world::NoAssets;
    world.run_camera(&mut assets, 1.)?;
    world.map.displayed = Some(1);
    world.actors.create(7, 0, None, 1)?;
    let id = world.actors.find(7, 0).unwrap();
    let frame = world.camera_system.frame.unwrap();
    let listener = world.voice_listener().unwrap();
    let place = |w: &mut World, x| {
        let [x, y, z] = transform_point(&frame.world, [x, 0., 1000.]);
        let actor = w.actors.get_mut(id).unwrap();
        actor.placement.position = crate::placement::Vector3::new(x, y, z);
        actor.run_display_matrix();
    };
    place(&mut world, -500.);
    let volume = world.voice_pan(&listener, id, 42).unwrap();
    world.audio.spatial.sources.push(Some(Source {
        map: 1,
        actor: Some(id),
        name: [0; 16],
        root: true,
        key: 1,
        volume,
        expires: u64::MAX,
        voice: true,
    }));
    world.capture_sound_listener(&mut assets)?;
    place(&mut world, 500.);
    let expected = world.voice_pan(&listener, id, 42).unwrap();
    assert_ne!(volume, expected);
    world.update_spatial_sources(&mut assets)?;
    assert_eq!(world.audio.spatial.sources[0].unwrap().volume, expected);
    Ok(())
}
