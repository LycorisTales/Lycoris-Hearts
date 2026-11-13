use super::*;
use crate::world::{PlaybackPolicy, World, camera::DisplayOption};

#[test]
fn wide_display_is_config_byte0_bit1_alone() -> io::Result<()> {
    let mut config = ConfigState::cleared()?;
    config.set_vibration_enabled(true);
    config.set_sound_output(2);
    config.set_wide_display(true);
    assert!(config.wide_display());
    assert_eq!(config.bytes()[0], 0b1011);
    config.set_wide_display(false);
    assert!(!config.wide_display());
    assert_eq!(config.bytes()[0], 0b1001);
    Ok(())
}

#[test]
fn the_live_option_owns_the_installed_and_saved_config_bit() -> io::Result<()> {
    let SessionSeed::Ready(mut seed) = SessionSeed::blank(
        GameBuild::Usa,
        "wide-display-fixture".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?
    else {
        unreachable!()
    };
    // A save written in 16:9, loaded into a 4:3 session.
    seed.state.config.set_wide_display(true);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert!(!world.display_option().widescreen());
    world.install_session_seed(*seed);
    let bit = |world: &World| {
        world
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.wide_display())
    };
    assert_eq!(bit(&world), Some(false));

    world.set_wide_display(true);
    assert_eq!(
        bit(&world),
        Some(true),
        "setting wide display sets the config bit"
    );
    assert!(world.messages.windows.session_widescreen);

    world.set_display_option(DisplayOption::from_config_byte(0x01));
    assert_eq!(bit(&world), Some(false));
    assert!(!world.messages.windows.session_widescreen);
    Ok(())
}
