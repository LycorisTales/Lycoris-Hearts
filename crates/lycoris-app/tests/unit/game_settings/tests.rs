use super::*;
#[test]
fn action_profile_migration_round_trip_and_section_reset() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "lycoris-action-migration-{}.json",
        std::process::id()
    ));
    let mut profile = ControllerProfile::built_in("custom-device".into(), true, false);
    profile
        .buttons
        .iter_mut()
        .find(|b| b.target == Ps2Button::Circle)
        .unwrap()
        .button = Some(42);
    profile.axes[0].invert = true;
    profile.stick_deadzone = 0.31;
    profile.trigger_deadzone = 0.23;
    let mut legacy_profile = serde_json::to_value(profile).map_err(io::Error::other)?;
    legacy_profile.as_object_mut().unwrap().remove("actions");
    let legacy = serde_json::json!({"selected_device":"custom-device","profiles":[legacy_profile]});
    fs::write(
        &path,
        serde_json::to_vec(&legacy).map_err(io::Error::other)?,
    )?;
    let mut settings = GameSettings::read(&path)?;
    assert_eq!(settings.binding_version, 2);
    let profile = settings.selected_profile().unwrap();
    assert_eq!(profile.stick_deadzone, 0.31);
    assert_eq!(profile.trigger_deadzone, 0.23);
    assert!(
        profile
            .action_bindings()
            .iter()
            .find(|b| b.action == "interact")
            .unwrap()
            .bindings
            .contains(&PhysicalBinding::Button(42))
    );
    game_actions::assign(&mut settings.keyboard_actions, "kick", None, false).unwrap();
    fs::write(
        &path,
        serde_json::to_vec(&settings).map_err(io::Error::other)?,
    )?;
    let loaded = GameSettings::read(&path)?;
    assert!(
        loaded
            .keyboard_actions
            .iter()
            .find(|b| b.action == "kick")
            .unwrap()
            .bindings
            .is_empty()
    );
    game_actions::assign(
        &mut settings.keyboard_actions,
        "settings",
        Some(PhysicalBinding::Key("KeyZ".into())),
        true,
    )
    .unwrap();
    reset_section(
        &mut settings.keyboard_actions,
        &game_actions::keyboard_defaults(),
        ActionGroup::Overworld,
    );
    assert!(
        settings
            .keyboard_actions
            .iter()
            .find(|b| b.action == "settings")
            .unwrap()
            .bindings
            .is_empty()
    );
    assert_eq!(
        settings
            .keyboard_actions
            .iter()
            .find(|b| b.action == "kick")
            .unwrap()
            .bindings,
        vec![PhysicalBinding::Key("KeyZ".into())]
    );
    fs::remove_file(path)?;
    Ok(())
}
/// A file saved before the field camp/map actions existed gains their
/// default keys instead of leaving Triangle and R1 unreachable.
#[test]
fn saved_bindings_gain_actions_added_later() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("lycoris-actions-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("game-settings.json");
    let mut old = GameSettings::default();
    old.keyboard_actions
        .retain(|binding| binding.action != "open_camp" && binding.action != "open_map");
    std::fs::write(&path, serde_json::to_vec(&old).map_err(io::Error::other)?)?;
    let loaded = GameSettings::read(&path)?;
    let camp = loaded
        .keyboard_actions
        .iter()
        .find(|binding| binding.action == "open_camp")
        .ok_or_else(|| io::Error::other("open_camp not migrated"))?;
    assert_eq!(camp.bindings, vec![PhysicalBinding::Key("KeyS".into())]);
    assert!(
        loaded
            .keyboard_actions
            .iter()
            .any(|binding| binding.action == "open_map")
    );
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn game_defaults_are_windowed_wide_and_unselected() {
    let s = GameSettings::default();
    assert_eq!(s.aspect_ratio, AspectRatio::Wide16x9);
    assert!(!s.fullscreen);
    assert!(s.selected_device.is_none());
}
#[test]
fn mappings_are_neutral_until_assigned_and_apply_deadzone() {
    let mut p = ControllerProfile::unmapped("device".into());
    assert!(!p.mapped_button_down(Ps2Button::Cross, &[true], &[], &[]));
    p.axes[0].axis = Some(0);
    assert_eq!(p.axis_value(Ps2Axis::LeftX, &[0.1]), 0.0);
    assert_eq!(p.axis_value(Ps2Axis::LeftX, &[1.0]), 1.0);
    p.axes[0].invert = true;
    assert_eq!(p.axis_value(Ps2Axis::LeftX, &[1.0]), -1.0);
    assert_eq!(p.axis_value(Ps2Axis::LeftX, &[f32::NAN]), 0.0);
}
#[test]
fn selected_profile_never_falls_back_to_another_device() {
    let s = GameSettings {
        selected_device: Some("missing".into()),
        profiles: vec![ControllerProfile::unmapped("other".into())],
        ..Default::default()
    };
    assert!(s.selected_profile().is_none());
}
#[test]
fn radial_deadzone_preserves_diagonal_direction() {
    let mut p = ControllerProfile::unmapped("device".into());
    p.axes[0].axis = Some(0);
    p.axes[1].axis = Some(1);
    assert_eq!(
        p.stick_pair(Ps2Axis::LeftX, Ps2Axis::LeftY, &[0.1, 0.1]),
        [0.0, 0.0]
    );
    let pair = p.stick_pair(Ps2Axis::LeftX, Ps2Axis::LeftY, &[0.12, 0.12]);
    assert!(pair[0] > 0.0);
    assert_eq!(pair[0], pair[1]);
    let pair = p.stick_pair(Ps2Axis::LeftX, Ps2Axis::LeftY, &[1.0, 1.0]);
    assert_eq!(pair, [1.0, 1.0]);
}
#[test]
fn ps2_square_mapping_preserves_deadzone_progress_and_direction() {
    let mut p = ControllerProfile::unmapped("device".into());
    p.axes[0].axis = Some(0);
    p.axes[1].axis = Some(1);
    let deadzone = p.stick_deadzone;
    for magnitude in [0.16_f32, 0.4, 0.7, 1.0] {
        let expected_edge = (magnitude - deadzone) / (1.0 - deadzone);
        for degrees in (0..360).step_by(7) {
            let angle = (degrees as f32).to_radians();
            let raw = [magnitude * angle.cos(), magnitude * angle.sin()];
            let pair = p.stick_pair(Ps2Axis::LeftX, Ps2Axis::LeftY, &raw);
            assert!(
                (pair[0].abs().max(pair[1].abs()) - expected_edge).abs() < 0.00001,
                "magnitude={magnitude} degrees={degrees} pair={pair:?}"
            );
            assert!(
                (pair[0] * raw[1] - pair[1] * raw[0]).abs() < 0.00001,
                "magnitude={magnitude} degrees={degrees} pair={pair:?}"
            );
        }
    }
}
#[test]
fn full_host_stick_reaches_the_ps2_outer_edge_at_every_angle() {
    let mut p = ControllerProfile::unmapped("device".into());
    p.axes[0].axis = Some(0);
    p.axes[1].axis = Some(1);
    for degrees in 0..360 {
        let angle = (degrees as f32).to_radians();
        let pair = p.stick_pair(Ps2Axis::LeftX, Ps2Axis::LeftY, &[angle.cos(), angle.sin()]);
        assert!(
            (pair[0].abs().max(pair[1].abs()) - 1.0).abs() < 0.00001,
            "degrees={degrees} pair={pair:?}"
        );
        let encode = |value: f32| ((value + 1.0) * 127.5).round() as u8;
        let pad = lycoris_engine::pad::Ps2PadState {
            connected: true,
            sticks: [encode(pair[0]), encode(pair[1]), 128, 128],
            ..Default::default()
        };
        let [x, y] = pad.native_stick_position();
        assert!(
            (x.hypot(y) - 90.0).abs() < 0.0001,
            "degrees={degrees} pair={pair:?} native={:?}",
            [x, y]
        );
        let intent = lycoris_engine::field_control::select_intent(
            0.0,
            y.atan2(x),
            x.hypot(y),
            true,
            0,
            1,
            1,
        );
        assert_eq!(intent.group, 1, "degrees={degrees} native={:?}", [x, y]);
    }
}
#[test]
fn trigger_pressure_survives_below_held_threshold() {
    let p = ControllerProfile::built_in("xbox".into(), true, false);
    let axes = [0.0, 0.0, 0.0, 0.0, -0.9, -1.0];
    assert!(!p.mapped_button_down(Ps2Button::L2, &[], &axes, &[]));
    assert!(p.mapped_pressure(Ps2Button::L2, &[], &axes, &[]) > 0);
}
#[test]
fn xbox_and_sony_physical_controls_drive_expected_ps2_buttons() {
    for (xbox, expected) in [
        (
            true,
            vec![
                Ps2Button::Cross,
                Ps2Button::Circle,
                Ps2Button::Square,
                Ps2Button::Triangle,
                Ps2Button::L1,
                Ps2Button::R1,
                Ps2Button::Select,
                Ps2Button::Start,
                Ps2Button::L3,
                Ps2Button::R3,
            ],
        ),
        (
            false,
            vec![
                Ps2Button::Square,
                Ps2Button::Cross,
                Ps2Button::Circle,
                Ps2Button::Triangle,
                Ps2Button::L1,
                Ps2Button::R1,
                Ps2Button::L2,
                Ps2Button::R2,
                Ps2Button::Select,
                Ps2Button::Start,
                Ps2Button::L3,
                Ps2Button::R3,
            ],
        ),
    ] {
        let profile = ControllerProfile::built_in("recognized".into(), xbox, !xbox);
        for (index, target) in expected.into_iter().enumerate() {
            let mut buttons = [false; 128];
            buttons[index] = true;
            let mut axes = [-1.0; 8];
            if !xbox && target == Ps2Button::L2 {
                axes[3] = 1.0;
            }
            if !xbox && target == Ps2Button::R2 {
                axes[4] = 1.0;
            }
            let active: Vec<_> = Ps2Button::ALL
                .into_iter()
                .filter(|b| profile.mapped_button_down(*b, &buttons, &axes, &[None]))
                .collect();
            assert_eq!(active, vec![target]);
        }
        for (angle, expected) in [
            (4500, vec![Ps2Button::Up, Ps2Button::Right]),
            (13500, vec![Ps2Button::Down, Ps2Button::Right]),
            (22500, vec![Ps2Button::Down, Ps2Button::Left]),
            (31500, vec![Ps2Button::Up, Ps2Button::Left]),
        ] {
            let active: Vec<_> = Ps2Button::ALL
                .into_iter()
                .filter(|b| profile.mapped_button_down(*b, &[], &[-1.0; 8], &[Some(angle)]))
                .collect();
            assert_eq!(active, expected);
        }
    }
}
#[test]
fn sony_trigger_button_cannot_bypass_configured_analog_threshold() {
    let profile = ControllerProfile::built_in("sony".into(), false, true);
    let mut buttons = [false; 128];
    buttons[6] = true;
    buttons[7] = true;
    let mut axes = [-1.0; 8];
    axes[3] = -0.9;
    axes[4] = -0.9;
    for target in [Ps2Button::L2, Ps2Button::R2] {
        assert!(!profile.mapped_button_down(target, &buttons, &axes, &[None]));
        assert!(profile.mapped_pressure(target, &buttons, &axes, &[None]) > 0);
    }
    axes[3] = 0.0;
    axes[4] = 0.0;
    assert!(profile.mapped_button_down(Ps2Button::L2, &buttons, &axes, &[None]));
    assert!(profile.mapped_button_down(Ps2Button::R2, &buttons, &axes, &[None]));
}
#[test]
fn generic_nonzero_hat_mapping_and_old_profile_default() {
    let mut profile = ControllerProfile::unmapped("generic".into());
    profile.buttons[0].hat_index = 2;
    profile.buttons[0].hat_direction = Some(0);
    assert!(!profile.mapped_button_down(Ps2Button::Up, &[], &[], &[Some(0), None, None]));
    assert!(profile.mapped_button_down(Ps2Button::Up, &[], &[], &[None, None, Some(31500)]));
    assert_eq!(
        profile.mapped_pressure(Ps2Button::Up, &[], &[], &[None, None, Some(0)]),
        255
    );
    let old =
        serde_json::json!({"target":"Up","button":null,"hat_direction":0,"trigger_axis":null});
    let binding: Result<ButtonBinding, _> = serde_json::from_value(old);
    assert!(binding.is_ok_and(|b| b.hat_index == 0));
}
#[test]
fn remembered_source_toggle_and_game_audio_defaults() {
    let mut settings = GameSettings::default();
    assert!(settings.remember_boot_source);
    assert!(settings.audio_device.is_none());
    settings.boot_source = Some(PathBuf::from("game.iso"));
    assert_eq!(
        settings.remembered_boot_source(),
        Some(Path::new("game.iso"))
    );
    settings.remember_boot_source = false;
    assert!(settings.remembered_boot_source().is_none());
    let old: Result<GameSettings, _> = serde_json::from_str("{}");
    assert!(old.is_ok_and(|s| s.remember_boot_source && s.audio_device.is_none()));
}
#[test]
fn saved_profile_takes_precedence_and_cancel_reopens_saved_mapping() {
    let mut custom = ControllerProfile::unmapped("recognized".into());
    custom.buttons[6].button = Some(42);
    let saved = GameSettings {
        selected_device: Some("recognized".into()),
        profiles: vec![custom],
        ..Default::default()
    };
    let mut editor = GameSettingsEditor::new(saved);
    editor.open();
    assert_eq!(
        editor
            .draft_settings()
            .selected_profile()
            .and_then(|p| p.buttons[6].button),
        Some(42)
    );
    editor.draft.profiles[0].buttons[6].button = Some(7);
    editor.cancel();
    assert!(!editor.is_open());
    editor.open();
    assert_eq!(
        editor
            .draft_settings()
            .selected_profile()
            .and_then(|p| p.buttons[6].button),
        Some(42)
    );
}
