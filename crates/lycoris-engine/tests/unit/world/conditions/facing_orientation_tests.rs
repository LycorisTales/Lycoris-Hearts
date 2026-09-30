use super::facing_yaws;
#[test]
fn door_operand_reads_authored_stand_rotation_and_field_boundary() -> std::io::Result<()> {
    use super::{BaseResult, facing_orientation};
    use crate::{
        actors::CreateOutcome,
        world::{EventAssets, PlaybackPolicy, World},
    };
    use lycoris_core::GameBuild;
    struct Stand;
    impl EventAssets for Stand {
        fn map_stand_position(
            &mut self,
            map: u32,
            index: u32,
        ) -> std::io::Result<Option<crate::trigger_entry::StandPose>> {
            assert_eq!((map, index), (740, 136));
            Ok(Some(crate::trigger_entry::StandPose {
                authored: [-3277.0, -13.0, -650.0],
                rotation: [0.0, 853.0 * std::f32::consts::PI / 2048.0, 0.0],
                empty: false,
            }))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(740);
    world.slot_defaults = (1, 0);
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        return Err(std::io::Error::other("hero creation refused"));
    };
    world
        .actors
        .get_mut(hero)
        .ok_or_else(|| std::io::Error::other("hero missing"))?
        .placement
        .posture
        .yaw = -1.721263;
    assert!(facing_orientation(&mut world, &mut Stand, 0x88000000, 0xa2e00000).is_none());
    world.field_active = true;
    assert_eq!(
        facing_orientation(&mut world, &mut Stand, 0x88000000, 0xa2e00000),
        Some(BaseResult::returned(false))
    );
    world
        .actors
        .get_mut(hero)
        .ok_or_else(|| std::io::Error::other("hero missing"))?
        .placement
        .posture
        .yaw = 853.0 * std::f32::consts::PI / 2048.0;
    assert_eq!(
        facing_orientation(&mut world, &mut Stand, 0x88000000, 0xa2e00000),
        Some(BaseResult::returned(true))
    );

    // The same selector with bit63 clear uses the stand's authored X/Z.
    let actor = world
        .actors
        .get_mut(hero)
        .ok_or_else(|| std::io::Error::other("hero missing"))?;
    actor.placement.position.x = -3277.0;
    actor.placement.position.z = -550.0;
    actor.placement.posture.yaw = std::f32::consts::PI;
    assert_eq!(
        facing_orientation(&mut world, &mut Stand, 0x88000000, 0x20a00000),
        Some(BaseResult::returned(true))
    );
    Ok(())
}

#[test]
fn debug_room_script117_absolute_cone_accepts_authored_facing() -> std::io::Result<()> {
    use super::{BaseResult, facing_orientation};
    use crate::{
        actors::CreateOutcome,
        world::{EventAssets, PlaybackPolicy, World},
    };
    use lycoris_core::GameBuild;

    struct Assets;
    impl EventAssets for Assets {}

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.slot_defaults = (1, 0);
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        return Err(std::io::Error::other("hero creation refused"));
    };

    world
        .actors
        .get_mut(hero)
        .ok_or_else(|| std::io::Error::other("hero missing"))?
        .placement
        .posture
        .yaw = -std::f32::consts::FRAC_PI_2;
    assert_eq!(
        facing_orientation(&mut world, &mut Assets, 0, 0x03380000),
        Some(BaseResult::returned(true))
    );
    world
        .actors
        .get_mut(hero)
        .ok_or_else(|| std::io::Error::other("hero missing"))?
        .placement
        .posture
        .yaw = 0.0;
    assert_eq!(
        facing_orientation(&mut world, &mut Assets, 0, 0x03380000),
        Some(BaseResult::returned(false))
    );
    Ok(())
}

#[test]
fn character_selector_supports_position_and_orientation_arms() -> std::io::Result<()> {
    use super::{BaseResult, facing_orientation};
    use crate::{
        actors::CreateOutcome,
        placement::Vector3,
        world::{EventAssets, PlaybackPolicy, World},
    };
    use lycoris_core::GameBuild;

    struct Assets;
    impl EventAssets for Assets {}

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    let CreateOutcome::Created(subject) = world.actors.create(1, 0, None, 0)? else {
        return Err(std::io::Error::other("subject creation refused"));
    };
    let CreateOutcome::Created(target) = world.actors.create(2, 0, None, 0)? else {
        return Err(std::io::Error::other("target creation refused"));
    };
    {
        let actor = world
            .actors
            .get_mut(subject)
            .ok_or_else(|| std::io::Error::other("subject missing"))?;
        actor.placement.position = Vector3::ZERO;
        actor.placement.posture.yaw = std::f32::consts::FRAC_PI_2;
    }
    {
        let actor = world
            .actors
            .get_mut(target)
            .ok_or_else(|| std::io::Error::other("target missing"))?;
        actor.placement.position = Vector3::new(10.0, 0.0, 0.0);
        actor.placement.posture.yaw = std::f32::consts::FRAC_PI_2;
    }

    // Subject 1, target 2, selector 1, zero offset, ten-degree tolerance.
    let word0 = 0x02000001;
    assert_eq!(
        facing_orientation(&mut world, &mut Assets, word0, 0x10a00000),
        Some(BaseResult::returned(true))
    );
    assert_eq!(
        facing_orientation(&mut world, &mut Assets, word0, 0x90a00000),
        Some(BaseResult::returned(true))
    );
    Ok(())
}
#[test]
fn orientation_compare_wraps_and_includes_native_boundary() {
    let tau = f32::from_bits(0x40c9_0fdb);
    assert!(facing_yaws(-0.1, tau - 0.1, 0.0));
    assert!(facing_yaws(0.0, 0.5, 0.5));
    assert!(!facing_yaws(0.0, 0.501, 0.5));
    assert!(facing_yaws(tau - 0.1, 0.1, 0.21));
    assert!(!facing_yaws(0.0, std::f32::consts::PI, 1.0));
}
#[test]
fn person_conditions_resolve_caller_locals_and_empty_party_slots() -> std::io::Result<()> {
    use super::super::{EventAssets, WorldHost};
    use super::*;
    use crate::world::PlaybackPolicy;
    use crate::{
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
        interpreter::ScriptSlot,
    };
    use lycoris_core::GameBuild;
    struct Assets;
    impl EventAssets for Assets {}
    let mut assets = Assets;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "conditions".into(),
        std::sync::Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    ready.state.people.get_mut(22).unwrap().prefix_mut()[0x10] = 0x10;
    ready.state.people.get_mut(22).unwrap().prefix_mut()[0x81] = 3;
    world.install_session_seed(seed.ready().unwrap().clone());
    let mut slot = ScriptSlot::empty(0);
    slot.defaults.character = 99;
    slot.values.local[8] = 22;
    let slots = [slot];
    let view = ConditionSlots::new(&slots, 0);
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(
        character_parameter_with_slot(&mut host, 0x000d26e9, 1, &view),
        Some(BaseResult::compared(0x80, 1, 1))
    );
    assert_eq!(
        character_parameter_with_slot(&mut host, 0x001226e9, 3, &view),
        Some(BaseResult::compared(0x80, 3, 3))
    );
    assert_eq!(
        character_parameter_with_slot(&mut host, 0x001a26ae, 0, &view),
        Some(BaseResult::compared(0x80, 0, 0))
    );
    assert_eq!(
        identity_with_slot(&mut host, 0x000026e9, &view),
        Some(BaseResult::returned(false))
    );
    assert_eq!(
        identity_with_slot(&mut host, 0x010026ae, &view),
        Some(BaseResult::returned(true))
    );
    Ok(())
}
