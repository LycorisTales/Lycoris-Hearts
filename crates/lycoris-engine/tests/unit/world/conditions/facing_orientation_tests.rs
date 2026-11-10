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
    // 2C91D0..2C9208: -0.1 wraps by fmodf then add.s 2pi. The adder keeps
    // one guard bit of -0.1 (exponent difference 6, its 5 lowest word bits
    // cleared), so the sum chops to 0x40C5DCA8 (ee-division-rounding.md
    // "Screen matrix check"); the exact sum would chop to 0x40C5DCA7.
    assert!(facing_yaws(-0.1, f32::from_bits(0x40c5_dca8), 0.0));
    assert!(!facing_yaws(-0.1, f32::from_bits(0x40c5_dca7), 0.0));
    assert_eq!((tau - 0.1).to_bits(), 0x40c5_dca8);
    assert!(facing_yaws(0.0, 0.5, 0.5));
    assert!(!facing_yaws(0.0, 0.501, 0.5));
    assert!(facing_yaws(tau - 0.1, 0.1, 0.21));
    assert!(!facing_yaws(0.0, std::f32::consts::PI, 1.0));
}

/// CheckCondition_17 2C8178..2C82A8 (base 0x11 point mode): the probe point
/// is add.s(mul.s(degree constant, 90), yaw) through fast_sincosf, then the
/// mula.s/madd.s turn of (0, 0, 100) and add.s of the position.
#[test]
fn line_of_sight_point_uses_fast_sincosf_and_cop1() {
    use crate::fall_control::ee;
    let word1 = (90 << 16) | 100;
    let point = super::line_of_sight_point([1.0, 2.0, 3.0], 0.25, word1);
    let angle = ee::add(ee::mul(f32::from_bits(0x3c8e_fa35), 90.0), 0.25);
    let [cos, sin] = crate::particles::math::fast_sincos(angle);
    let x = ee::add(ee::add(ee::mul(0.0, cos), ee::mul(100.0, sin)), 1.0);
    let z = ee::add(
        ee::add(ee::mul(0.0, ee::neg(sin)), ee::mul(100.0, cos)),
        3.0,
    );
    assert_eq!(
        point.map(f32::to_bits),
        [x.to_bits(), 2f32.to_bits(), z.to_bits()]
    );
}
