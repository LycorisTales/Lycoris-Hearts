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
fn orientation_compare_wraps_and_includes_native_boundary() {
    let tau = f32::from_bits(0x40c9_0fdb);
    assert!(facing_yaws(-0.1, tau - 0.1, 0.0));
    assert!(facing_yaws(0.0, 0.5, 0.5));
    assert!(!facing_yaws(0.0, 0.501, 0.5));
    assert!(facing_yaws(tau - 0.1, 0.1, 0.21));
    assert!(!facing_yaws(0.0, std::f32::consts::PI, 1.0));
}
