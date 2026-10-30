use super::facing_yaws;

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
fn missing_stand_in_orientation_mode_compares_angle_zero_outside_the_field() -> std::io::Result<()>
{
    use super::{BaseResult, facing_orientation};
    use crate::{
        actors::CreateOutcome,
        world::{EventAssets, PlaybackPolicy, World},
    };
    use lycoris_core::GameBuild;

    struct Assets;
    impl EventAssets for Assets {}

    // USA 2C93A0: a failed stand lookup gives target angle 0; 2C8E10 has no
    // field gate, so `field_active` stays false here.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(1);
    let CreateOutcome::Created(subject) = world.actors.create(1, 0, None, 0)? else {
        return Err(std::io::Error::other("subject creation refused"));
    };
    // Subject 1, stand 5 (absent), selector 2, orientation, ten-degree tolerance.
    let (word0, word1) = (0x0500_0001, 0xa0a0_0000);
    assert_eq!(
        facing_orientation(&mut world, &mut Assets, word0, word1),
        Some(BaseResult::returned(true))
    );
    world
        .actors
        .get_mut(subject)
        .ok_or_else(|| std::io::Error::other("subject missing"))?
        .placement
        .posture
        .yaw = std::f32::consts::FRAC_PI_2;
    assert_eq!(
        facing_orientation(&mut world, &mut Assets, word0, word1),
        Some(BaseResult::returned(false))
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
