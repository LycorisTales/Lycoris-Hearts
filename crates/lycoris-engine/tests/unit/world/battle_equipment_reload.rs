use crate::{
    actors::{ActorId, CreateOutcome},
    animation_colour::{
        ColourControllerTrack, ColourDestination, ColourModelLayout, ColourModelNode,
        ColourObjectId, ControllerChannel, ControllerInterface, ModelColourState,
    },
    animation_driver::{ActorPose, ClipAddress, PoseOutcome, PoseRequest, ResolvedClip},
    animation_precreate::PrecreatedRowState,
    complement::{AnimationRequest, ClipFacts, SwitchArm, behaviour},
    world::{EventAssets, PlaybackPolicy, World, battle_actors::BattlePlugins},
};
use lycoris_core::GameBuild;
use std::{io, sync::Arc};

/// Every clip is twenty frames of one track named "Same", whose one channel
/// carries `selector`.
struct Clips {
    selector: u8,
}

impl EventAssets for Clips {
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(ResolvedClip {
            clip: ClipFacts {
                length: 20.0,
                had_controller: had,
                ..Default::default()
            },
            tracks: 1,
            root_track: None,
            root_rotation_track: None,
            last_key_frame: 20.0,
        }))
    }
    fn animation_binding_tracks(
        &mut self,
        _: ClipAddress,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        Ok(Some(vec![ColourControllerTrack {
            name: same(),
            name_hash: 0,
            lookup_name: self.selector < 0xf0,
            channels: vec![ControllerChannel {
                type_id: 1,
                selector: self.selector,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 0,
                key_count: 1,
                parameter: Vec::new(),
            }],
        }]))
    }
    fn animation_controller_flags(&mut self, _: ClipAddress) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([0, 0]))
    }
    fn sample_pose(
        &mut self,
        _: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        pose.prepare(1)?;
        pose.clear();
        Ok(Some(PoseOutcome {
            tracks: 1,
            ..Default::default()
        }))
    }
    fn sample_retained_pose(
        &mut self,
        request: PoseRequest<'_>,
        _: Arc<[u8]>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.sample_pose(request, pose)
    }
    fn retained_clip_facts(
        &mut self,
        address: ClipAddress,
        _: Arc<[u8]>,
        frame: f32,
        had: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        self.clip_facts_at(address, frame, had)
    }
    fn retained_animation_binding_tracks(
        &mut self,
        address: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<Vec<ColourControllerTrack>>> {
        self.animation_binding_tracks(address)
    }
    fn retained_animation_controller_flags(
        &mut self,
        address: ClipAddress,
        _: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        self.animation_controller_flags(address)
    }
}

fn same() -> [u8; 16] {
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Same");
    name
}

/// Two model nodes, both named "Same".
fn model() -> io::Result<ModelColourState> {
    let nodes = (0..2)
        .map(|node| {
            let object = ColourObjectId {
                tree_offset: 0,
                node,
            };
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name: same(),
                name_hash: 390,
                object,
                destination: ColourDestination::Mesh(object),
            }
        })
        .collect();
    ModelColourState::new(Arc::new(ColourModelLayout { nodes }))
}

/// A battle animation set of three rows, all one version 9 HFAS clip whose
/// one track is named "Same" and carries `selector`.
fn battle_set(selector: u8) -> Arc<[u8]> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&6u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 24]);
    let mut row = [0u8; 0x80];
    row[..4].copy_from_slice(b"HFAS");
    row[0x10..0x14].copy_from_slice(&1u32.to_le_bytes());
    row[0x14..0x18].copy_from_slice(&1u32.to_le_bytes());
    row[0x18..0x1c].copy_from_slice(&9u32.to_le_bytes());
    row[0x30..0x34].copy_from_slice(&0x40u32.to_le_bytes());
    row[0x40..0x44].copy_from_slice(b"Same");
    row[0x54..0x56].copy_from_slice(&1i16.to_le_bytes());
    row[0x63] = selector;
    bytes.extend_from_slice(&row);
    bytes.into()
}

/// A battle character whose slot 0 holds a battle set, with its model
/// attached and the given loader plugin.
fn loader_character(world: &mut World, loader: u16, selector: u8) -> io::Result<ActorId> {
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        return Err(io::Error::other("the loader character is not created"));
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(0, 0xc04);
    actor.animation.loaded_sources[0] = Some(battle_set(selector));
    actor.animation.colours = Some(model()?);
    let mut plugin = BattlePlugins::default();
    plugin.ids[1] = loader;
    world.battle.plugins.insert(id, plugin);
    Ok(id)
}

fn idle() -> AnimationRequest {
    AnimationRequest {
        index: 1,
        slot: 0,
        behaviour: behaviour::REPLACE,
        ..Default::default()
    }
}

fn switch(
    world: &mut World,
    assets: &mut Clips,
    id: ActorId,
    request: AnimationRequest,
    arm: SwitchArm,
) -> io::Result<()> {
    assert!(world.animation.park(&mut world.actors, id, request));
    world
        .animation
        .take_switch(&mut world.actors, assets, id, arm, 1.0)
}

fn set_cursor(world: &mut World, id: ActorId, cursor: usize) {
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours.as_mut().unwrap().name_cursor = cursor;
}

fn animation(world: &World, id: ActorId) -> &crate::animation_driver::ActorAnimation {
    &world.actors.get(id).unwrap().animation
}

fn colours(world: &World, id: ActorId) -> &ModelColourState {
    animation(world, id).colours.as_ref().unwrap()
}

#[test]
fn loader_precreates_the_active_slot_while_nothing_plays() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0 };
    let id = loader_character(&mut world, 0x201, 0)?;
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    assert_eq!(animation(&world, id).precreated_mode(0), Some(1));
    assert_eq!(animation(&world, id).precreated_mode(1), None);
    let table = animation(&world, id).precreated_sources[0]
        .as_ref()
        .unwrap();
    assert_eq!(table.row_bound_targets(1), Some(&[Some(0)][..]));
    Ok(())
}

#[test]
fn loader_leaves_other_loaders_and_a_queued_slot_alone() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0 };
    let id = loader_character(&mut world, 0x200, 0)?;
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    assert_eq!(animation(&world, id).precreated_mode(0), None);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = loader_character(&mut world, 0x201, 0)?;
    assert!(world.animation.park(&mut world.actors, id, idle()));
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    assert_eq!(
        animation(&world, id).precreated_mode(0),
        None,
        "a queued clip keeps its slot as it is"
    );
    Ok(())
}

#[test]
fn loader_releases_the_slot_that_is_no_longer_active() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0 };
    let id = loader_character(&mut world, 0x201, 0)?;
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(1, 0xc05);
    actor.animation.loaded_sources[1] = Some(battle_set(0));
    actor.animation.motion_active_slot = 1;
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    assert_eq!(animation(&world, id).precreated_mode(0), None);
    assert_eq!(animation(&world, id).precreated_mode(1), Some(1));
    Ok(())
}

/// An armour change detaches the model under the running idle. With the
/// active slot precreated the detach stops the idle, and the new model's first
/// idle binds a fresh controller.
#[test]
fn armour_reload_stops_the_idle_and_the_new_model_binds_again() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0 };
    let id = loader_character(&mut world, 0x201, 0)?;
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    world.detach_animation_data_with_scripts(&mut assets, None, id, 0x80, true)?;
    assert!(world.actors.get(id).unwrap().anim.running().is_none());
    assert_eq!(animation(&world, id).precreated_mode(0), None);
    world.actors.get_mut(id).unwrap().animation.colours = Some(model()?);
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    assert_eq!(animation(&world, id).precreated_mode(0), Some(1));
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    assert!(world.actors.get(id).unwrap().anim.running().is_some());
    assert!(!animation(&world, id).main_controller_unbound());
    Ok(())
}

/// Without the precreated slot the idle runs on into the new model with no
/// controller bound to it; it publishes nothing and the Run goes on.
#[test]
fn unchecked_reload_keeps_the_idle_unbound_and_it_publishes_nothing() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0 };
    let id = loader_character(&mut world, 0x200, 0)?;
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    world.detach_animation_data_with_scripts(&mut assets, None, id, 0x80, true)?;
    assert!(world.actors.get(id).unwrap().anim.running().is_some());
    world.actors.get_mut(id).unwrap().animation.colours = Some(model()?);
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::ForcedReplace,
    )?;
    assert!(animation(&world, id).main_controller_unbound());
    world
        .animation
        .publish_actor_tick(&mut world.actors, &mut assets, id, 1.0, None)?;
    Ok(())
}

#[test]
fn switching_rows_empties_the_outgoing_mode1_row() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0 };
    let id = loader_character(&mut world, 0x201, 0)?;
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    let ready = Some(PrecreatedRowState::ComponentsReady);
    assert_eq!(animation(&world, id).precreated_row_state(0, 1), ready);
    let second = AnimationRequest { index: 2, ..idle() };
    switch(
        &mut world,
        &mut assets,
        id,
        second,
        SwitchArm::ForcedReplace,
    )?;
    let bare = Some(PrecreatedRowState::Bare);
    assert_eq!(animation(&world, id).precreated_row_state(0, 1), bare);
    assert_eq!(animation(&world, id).precreated_row_state(0, 2), ready);
    Ok(())
}

#[test]
fn a_prebound_row_keeps_its_node_and_the_cursor() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0 };
    let id = loader_character(&mut world, 0x201, 0)?;
    // The pre-bind searches from node 1 and finds it.
    set_cursor(&mut world, id, 1);
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    set_cursor(&mut world, id, 0);
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    assert_eq!(colours(&world, id).main_targets, Some(vec![Some(1)]));
    assert_eq!(colours(&world, id).name_cursor, 0);
    Ok(())
}

#[test]
fn a_rows_first_creation_keeps_its_node() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0 };
    let id = loader_character(&mut world, 0x200, 0)?;
    assert!(world.precreate_animation_with_scripts(&mut assets, None, id, 0, 1)?);
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    assert_eq!(colours(&world, id).main_targets, Some(vec![Some(0)]));
    assert!(world.animation.stop_animation(&mut world.actors, id));
    set_cursor(&mut world, id, 1);
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    assert_eq!(colours(&world, id).main_targets, Some(vec![Some(0)]));
    assert_eq!(
        colours(&world, id).name_cursor,
        1,
        "the kept node is not searched again"
    );
    Ok(())
}

#[test]
fn a_prebound_row_drops_an_unsearched_track_below_f0() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = Clips { selector: 0xe5 };
    let id = loader_character(&mut world, 0x201, 0xe5)?;
    world.battle_loader_check_animation_precreate(&mut assets, None, id)?;
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    let entries = colours(&world, id).main_entries.as_ref().unwrap();
    assert!(!entries.is_empty());
    let absent = ControllerInterface::Absent;
    assert!(entries.iter().all(|entry| entry.interface == absent));
    // A row created without the pre-bind searches the name itself.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = loader_character(&mut world, 0x200, 0xe5)?;
    assert!(world.precreate_animation_with_scripts(&mut assets, None, id, 0, 1)?);
    switch(
        &mut world,
        &mut assets,
        id,
        idle(),
        SwitchArm::NothingRunning,
    )?;
    let entries = colours(&world, id).main_entries.as_ref().unwrap();
    let present = ControllerInterface::Present;
    assert!(entries.iter().any(|entry| entry.interface == present));
    Ok(())
}
