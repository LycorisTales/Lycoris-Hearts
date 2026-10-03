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
    assert_eq!(settings.binding_version, 3);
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
    settings.selected_device = None;
    settings.keyboard_mode = ControlsMode::Advanced;
    let mut editor = ControlsEditor::new();
    editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("settings".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyZ".into())),
        false,
    );
    editor.resolve_conflict(&mut settings, true);
    editor.reset_group(&mut settings, ActionGroup::Overworld);
    assert!(
        settings
            .action_assignment("settings", BindingSource::Keyboard)
            .0
            .is_empty()
    );
    assert_eq!(
        settings
            .action_assignment("kick", BindingSource::Keyboard)
            .0,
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
    let camp = loaded.resolve_keyboard(InputContext::Overworld, &["KeyS".into()]);
    assert_eq!(
        camp.held & Ps2Button::Triangle.bit(),
        Ps2Button::Triangle.bit()
    );
    assert_eq!(
        loaded
            .action_assignment("open_map", BindingSource::Keyboard)
            .0,
        vec![PhysicalBinding::Key("KeyE".into())]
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

fn controller_fixture(kind: DeviceKind) -> ControllerDeviceView {
    let (id, name, axes, buttons, vendor, product) = match kind {
        DeviceKind::Xbox => (
            "xinput:0",
            "XInput Controller 1",
            vec![0, 1, 2, 3, 4, 5],
            (0..10).collect(),
            None,
            None,
        ),
        DeviceKind::DualShock4 => (
            "directinput:ds4",
            "Wireless Controller",
            vec![0, 1, 2, 3, 4, 5],
            (0..14).collect(),
            Some(0x054c),
            Some(0x09cc),
        ),
        DeviceKind::DualSense => (
            "directinput:dualsense",
            "Wireless Controller",
            vec![0, 1, 2, 3, 4, 5],
            (0..15).collect(),
            Some(0x054c),
            Some(0x0ce6),
        ),
        DeviceKind::Generic => (
            "directinput:sparse",
            "Custom Pad",
            vec![0, 5],
            vec![7],
            None,
            None,
        ),
    };
    let mut raw_axes = vec![0.0; 8];
    for index in &axes {
        if kind.trigger_name(*index).is_some() {
            raw_axes[*index] = -1.0;
        }
    }
    ControllerDeviceView {
        id: id.into(),
        name: name.into(),
        kind,
        vendor_id: vendor,
        product_id: product,
        connected: true,
        buttons: vec![false; 128],
        axes: raw_axes,
        hats: vec![None; 4],
        available_axes: axes,
        available_buttons: buttons,
        available_hats: if kind == DeviceKind::Generic {
            vec![2]
        } else {
            vec![0]
        },
    }
}
fn settings_with_controller(device: &ControllerDeviceView) -> GameSettings {
    GameSettings {
        selected_device: Some(device.id.clone()),
        profiles: vec![ControllerProfile::for_device(device)],
        ..Default::default()
    }
}
#[test]
fn fresh_controller_initialization_uses_the_standard_simple_ps2_profile_once() {
    for kind in [
        DeviceKind::Xbox,
        DeviceKind::DualShock4,
        DeviceKind::DualSense,
    ] {
        let mut device = controller_fixture(kind);
        // Discovery membership establishes attachment before the host has
        // selected/polled this device and set its live connected flag.
        device.connected = false;
        let mut settings = GameSettings::default();
        assert!(!settings.controls_initialized);
        assert!(settings.initialize_connected_controller(std::slice::from_ref(&device)));
        assert!(settings.controls_initialized);
        assert_eq!(
            settings.selected_device.as_deref(),
            Some(device.id.as_str())
        );
        assert_eq!(settings.controls_mode(), ControlsMode::Simple);
        assert_eq!(
            settings.selected_profile().unwrap(),
            &ControllerProfile::for_device(&device)
        );
        assert_eq!(
            settings
                .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
                .held,
            Ps2Button::Cross.bit()
        );
        let retained = settings.clone();
        let another = controller_fixture(DeviceKind::Generic);
        assert!(!settings.initialize_connected_controller(&[another]));
        assert!(!settings.initialize_connected_controller(&[]));
        assert_eq!(settings, retained);
    }
}
#[test]
fn fresh_keyboard_only_settings_wait_for_the_first_attached_controller() {
    let mut settings = GameSettings::default();
    let keyboard = settings.clone();
    assert!(!settings.initialize_connected_controller(&[]));
    assert_eq!(settings, keyboard);
    assert_eq!(settings.controls_mode(), ControlsMode::Simple);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyI".into()])
            .sticks[1],
        -1.0
    );
    let device = controller_fixture(DeviceKind::Xbox);
    assert!(settings.initialize_connected_controller(&[device]));
}
#[test]
fn initialization_preserves_explicit_keyboard_only_and_existing_custom_profiles() {
    let device = controller_fixture(DeviceKind::Xbox);
    let mut editor = ControlsEditor::new();
    let mut keyboard_only = GameSettings::default();
    assert!(editor.select_device(&mut keyboard_only, None));
    assert!(keyboard_only.controls_initialized);
    let preserved = keyboard_only.clone();
    assert!(!keyboard_only.initialize_connected_controller(std::slice::from_ref(&device)));
    assert_eq!(keyboard_only, preserved);
    let bytes = serde_json::to_vec(&keyboard_only).unwrap();
    let mut reloaded = GameSettings::from_json_bytes(&bytes).unwrap();
    assert!(!reloaded.initialize_connected_controller(std::slice::from_ref(&device)));
    assert_eq!(reloaded, keyboard_only);

    let mut customized = settings_with_controller(&device);
    customized.profiles[0].mode = ControlsMode::Advanced;
    customized.profiles[0].keyboard_overrides = vec![ActionBinding {
        action: "menu_confirm".into(),
        bindings: vec![PhysicalBinding::Key("KeyV".into())],
    }];
    let preserved = customized.clone();
    let other = controller_fixture(DeviceKind::DualSense);
    assert!(!customized.initialize_connected_controller(&[other]));
    assert_eq!(customized, preserved);
    assert_eq!(
        customized.selected_device.as_deref(),
        Some(device.id.as_str())
    );

    let mut custom_keys = GameSettings::default();
    custom_keys.keyboard_mode = ControlsMode::Advanced;
    custom_keys.keyboard_actions = customized.profiles[0].keyboard_overrides.clone();
    let preserved = custom_keys.clone();
    assert!(!custom_keys.initialize_connected_controller(&[device]));
    assert_eq!(custom_keys, preserved);
}
#[test]
fn older_saved_none_selection_is_established_instead_of_auto_initialized() {
    let mut old = serde_json::to_value(GameSettings::default()).unwrap();
    old.as_object_mut().unwrap().remove("controls_initialized");
    let mut settings = GameSettings::from_json_bytes(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(settings.controls_initialized);
    assert!(!settings.initialize_connected_controller(&[controller_fixture(DeviceKind::Xbox)]));
    assert!(settings.selected_device.is_none());
}
#[test]
fn restore_controls_defaults_selects_simple_ps2_and_keeps_inactive_overrides() {
    let mut device = controller_fixture(DeviceKind::DualSense);
    device.connected = false;
    let mut settings = settings_with_controller(&device);
    let retained_controller = vec![ActionBinding {
        action: "kick".into(),
        bindings: vec![PhysicalBinding::Button(3)],
    }];
    let retained_keyboard = vec![ActionBinding {
        action: "menu_confirm".into(),
        bindings: vec![PhysicalBinding::Key("KeyV".into())],
    }];
    {
        let profile = settings.selected_profile_mut().unwrap();
        profile.mode = ControlsMode::Advanced;
        profile.actions = Some(retained_controller.clone());
        profile.keyboard_overrides = retained_keyboard.clone();
        profile.base_mapping.as_mut().unwrap().buttons[0].keyboard = Some("KeyC".into());
        profile.stick_deadzone = 0.8;
        profile.trigger_deadzone = 0.7;
        profile.direction_threshold = 0.6;
    }
    let another = controller_fixture(DeviceKind::Xbox);
    settings
        .profiles
        .push(ControllerProfile::for_device(&another));
    let retained_other = settings.profiles[1].clone();
    let mut editor = ControlsEditor::new();
    assert!(editor.restore_controls_defaults(&mut settings, &[another, device.clone()]));
    assert_eq!(
        settings.selected_device.as_deref(),
        Some(device.id.as_str())
    );
    assert!(settings.controls_initialized);
    assert_eq!(settings.controls_mode(), ControlsMode::Simple);
    let expected = ControllerProfile::for_device(&device);
    let profile = settings.selected_profile().unwrap();
    assert_eq!(profile.base_mapping, expected.base_mapping);
    assert_eq!(profile.stick_deadzone, expected.stick_deadzone);
    assert_eq!(profile.trigger_deadzone, expected.trigger_deadzone);
    assert_eq!(profile.direction_threshold, expected.direction_threshold);
    assert_eq!(profile.actions, Some(retained_controller));
    assert_eq!(profile.keyboard_overrides, retained_keyboard);
    assert_eq!(settings.profiles[1], retained_other);
    assert!(editor.waiting_for_release());
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Menus, &["KeyV".into()])
            .held,
        0
    );
}
#[test]
fn restore_controls_defaults_uses_an_attached_controller_and_recovers_missing_base() {
    let device = controller_fixture(DeviceKind::Xbox);
    let mut settings = GameSettings {
        controls_initialized: true,
        keyboard_mode: ControlsMode::Advanced,
        selected_device: Some("missing-controller".into()),
        ..Default::default()
    };
    let mut editor = ControlsEditor::new();
    assert!(editor.restore_controls_defaults(&mut settings, std::slice::from_ref(&device)));
    assert_eq!(
        settings.selected_device.as_deref(),
        Some(device.id.as_str())
    );
    assert_eq!(
        settings.selected_profile().unwrap(),
        &ControllerProfile::for_device(&device)
    );
    assert_eq!(settings.controls_mode(), ControlsMode::Simple);
    assert!(!settings.initialize_connected_controller(&[]));
    assert_eq!(
        settings.selected_device.as_deref(),
        Some(device.id.as_str())
    );
    let profile = settings.selected_profile_mut().unwrap();
    profile.mode = ControlsMode::Advanced;
    profile.base_mapping = None;
    assert!(editor.restore_controls_defaults(&mut settings, &[device.clone()]));
    assert_eq!(
        settings.selected_profile().unwrap().base_mapping,
        ControllerProfile::for_device(&device).base_mapping
    );
    assert_eq!(settings.controls_mode(), ControlsMode::Simple);

    let mut keyboard = GameSettings::default();
    keyboard.keyboard_mode = ControlsMode::Advanced;
    keyboard.keyboard_base = None;
    assert!(editor.restore_controls_defaults(&mut keyboard, &[]));
    assert!(keyboard.selected_device.is_none());
    assert_eq!(keyboard.controls_mode(), ControlsMode::Simple);
    assert_eq!(keyboard.keyboard_base, Some(Ps2Mapping::keyboard_default()));
}
#[test]
fn unknown_controller_defaults_never_dispatch_keyboard_columns_as_controller_inputs() {
    let device = controller_fixture(DeviceKind::Generic);
    let mut settings = GameSettings::default();
    let mut editor = ControlsEditor::new();
    assert!(editor.restore_controls_defaults(&mut settings, std::slice::from_ref(&device)));
    assert_eq!(settings.controls_mode(), ControlsMode::Simple);
    let base = settings.controls_base().unwrap();
    assert!(base.buttons.iter().all(|row| row.controller.is_none()));
    assert!(base.axes.iter().all(|row| row.controller.is_none()));
    let mut raw_buttons = device.buttons.clone();
    raw_buttons[7] = true;
    let input = settings.resolve_controller(
        InputContext::Menus,
        &raw_buttons,
        &[1.0, 0.0, 0.0, 0.0, 0.0, -1.0],
        &[None, None, Some(0)],
    );
    assert_eq!(input.held, 0);
    assert_eq!(input.sticks, [0.0; 4]);
    assert_eq!(input.pressure, [0; 12]);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
            .held,
        Ps2Button::Cross.bit()
    );
}
#[test]
fn simple_keyboard_covers_the_entire_pad_in_every_context() {
    let settings = GameSettings::default();
    let keys: Vec<_> = settings
        .keyboard_base
        .as_ref()
        .unwrap()
        .buttons
        .iter()
        .filter_map(|b| b.keyboard.clone())
        .collect();
    for context in [
        InputContext::Overworld,
        InputContext::Menus,
        InputContext::FreeCursor,
        InputContext::DialogueEvents,
        InputContext::DebugEntry,
    ] {
        assert_eq!(settings.resolve_keyboard(context, &keys).held, u16::MAX);
        for axis in Ps2Axis::ALL {
            let row = settings
                .keyboard_base
                .as_ref()
                .unwrap()
                .axes
                .iter()
                .find(|a| a.target == axis)
                .unwrap();
            let negative = row.negative_key.clone().unwrap();
            let positive = row.positive_key.clone().unwrap();
            assert_eq!(
                settings
                    .resolve_keyboard(context, &[negative.clone()])
                    .sticks[axis.index()],
                -1.0
            );
            assert_eq!(
                settings
                    .resolve_keyboard(context, &[positive.clone()])
                    .sticks[axis.index()],
                1.0
            );
            assert_eq!(
                settings
                    .resolve_keyboard(context, &[negative, positive])
                    .sticks[axis.index()],
                0.0
            );
        }
    }
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["F1".into()])
            .applications,
        vec![game_actions::ApplicationAction::Settings]
    );
    assert_eq!(Ps2Target::all().len(), 28);
}
#[test]
fn playtest_shortcuts_preserve_recovery_keys_and_native_pad_input_in_both_modes() {
    use game_actions::ApplicationAction;
    let device = controller_fixture(DeviceKind::Xbox);
    for mut settings in [GameSettings::default(), settings_with_controller(&device)] {
        let mut editor = ControlsEditor::new();
        for mode in [ControlsMode::Simple, ControlsMode::Advanced] {
            editor.set_mode(&mut settings, mode);
            for context in [
                InputContext::Overworld,
                InputContext::Menus,
                InputContext::FreeCursor,
                InputContext::DialogueEvents,
                InputContext::DebugEntry,
            ] {
                for (key, action) in [
                    ("F1", ApplicationAction::Settings),
                    ("F5", ApplicationAction::SaveState),
                    ("F6", ApplicationAction::Pause),
                    ("F7", ApplicationAction::TogglePlaytest),
                    ("F8", ApplicationAction::MarkPlaytestMoment),
                    ("F9", ApplicationAction::LoadState),
                    ("F11", ApplicationAction::Fullscreen),
                ] {
                    assert_eq!(
                        settings.resolve_keyboard(context, &[key.into()]),
                        game_actions::ResolvedInput {
                            applications: vec![action],
                            ..Default::default()
                        },
                        "{key} in {context:?}, {mode:?}"
                    );
                }
                let input = settings.resolve_keyboard(
                    context,
                    &["ArrowUp".into(), "KeyZ".into(), "F7".into(), "F8".into()],
                );
                assert_eq!(input.held, Ps2Button::Up.bit() | Ps2Button::Cross.bit());
                assert_eq!(
                    input.applications,
                    vec![
                        ApplicationAction::TogglePlaytest,
                        ApplicationAction::MarkPlaytestMoment
                    ]
                );
            }
        }
    }
}
#[test]
fn playtest_application_bindings_remap_clear_persist_and_restore_without_changing_the_pad() {
    use game_actions::ApplicationAction;
    let mut settings = GameSettings::default();
    let mut editor = ControlsEditor::new();
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    let base = settings.controls_base().cloned();
    let rows = editor.advanced_rows(&settings, ActionGroup::Application, None);
    for (id, key) in [("toggle_playtest", "F7"), ("mark_playtest_moment", "F8")] {
        let row = rows
            .iter()
            .find(|row| row.target == BindingEditTarget::Advanced(id.into()))
            .unwrap();
        assert_eq!(row.keyboard, key);
        assert!(row.keyboard_inherited && row.keyboard_editable);
    }
    let unchanged = settings.clone();
    assert!(!editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("toggle_playtest".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("F9".into())),
        false
    ));
    assert_eq!(
        editor.pending_conflict().unwrap().conflicts,
        vec![BindingEditTarget::Advanced("load_state".into())]
    );
    editor.resolve_conflict(&mut settings, false);
    assert_eq!(settings, unchanged);
    assert!(editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("toggle_playtest".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyC".into())),
        false
    ));
    assert!(editor.clear(
        &mut settings,
        BindingEditTarget::Advanced("mark_playtest_moment".into()),
        BindingSource::Keyboard
    ));
    let bytes = serde_json::to_vec(&settings).unwrap();
    settings = GameSettings::from_json_bytes(&bytes).unwrap();
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyC".into()])
            .applications,
        vec![ApplicationAction::TogglePlaytest]
    );
    assert!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["F7".into(), "F8".into()])
            .applications
            .is_empty()
    );
    editor.set_mode(&mut settings, ControlsMode::Simple);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["F7".into(), "F8".into()])
            .applications,
        vec![ApplicationAction::TogglePlaytest]
    );
    assert!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyC".into()])
            .applications
            .is_empty()
    );
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyC".into()])
            .applications,
        vec![ApplicationAction::TogglePlaytest]
    );
    editor.reset_group(&mut settings, ActionGroup::Application);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["F7".into(), "F8".into()])
            .applications,
        vec![
            ApplicationAction::TogglePlaytest,
            ApplicationAction::MarkPlaytestMoment
        ]
    );
    assert_eq!(settings.controls_base().cloned(), base);
}
#[test]
fn loaded_custom_keyboard_pad_keys_disable_new_playtest_shortcuts_in_both_modes() {
    for saved_mode in [ControlsMode::Simple, ControlsMode::Advanced] {
        let mut original = GameSettings {
            keyboard_mode: saved_mode,
            ..Default::default()
        };
        let base = original.keyboard_base.as_mut().unwrap();
        base.assign(
            Ps2Target::Button(Ps2Button::Cross),
            BindingSource::Keyboard,
            Some(PhysicalBinding::Key("F7".into())),
        )
        .unwrap();
        base.assign(
            Ps2Target::AxisDirection {
                axis: Ps2Axis::LeftX,
                positive: true,
            },
            BindingSource::Keyboard,
            Some(PhysicalBinding::Key("F8".into())),
        )
        .unwrap();
        let preserved_base = original.keyboard_base.clone();
        let mut loaded =
            GameSettings::from_json_bytes(&serde_json::to_vec(&original).unwrap()).unwrap();
        assert_eq!(loaded.keyboard_mode, saved_mode);
        assert_eq!(loaded.keyboard_base, preserved_base);
        let mut editor = ControlsEditor::new();
        for id in PLAYTEST_ACTION_IDS {
            assert_eq!(
                loaded.action_assignment(id, BindingSource::Keyboard),
                (Vec::new(), false)
            );
            let row = editor
                .advanced_rows(&loaded, ActionGroup::Application, None)
                .into_iter()
                .find(|row| row.target == BindingEditTarget::Advanced(id.into()))
                .unwrap();
            assert_eq!(row.keyboard, "Unassigned");
            assert!(!row.keyboard_inherited);
        }
        for mode in [ControlsMode::Simple, ControlsMode::Advanced] {
            editor.set_mode(&mut loaded, mode);
            let input =
                loaded.resolve_keyboard(InputContext::Overworld, &["F7".into(), "F8".into()]);
            assert_eq!(input.held, Ps2Button::Cross.bit());
            assert_eq!(input.sticks[0], 1.0);
            assert!(input.applications.is_empty());
            assert_eq!(loaded.keyboard_base, preserved_base);
        }
        let reloaded =
            GameSettings::from_json_bytes(&serde_json::to_vec(&loaded).unwrap()).unwrap();
        assert_eq!(reloaded, loaded);
    }
}
#[test]
fn loaded_controller_keyboard_overrides_keep_their_keys_across_modes_and_reload() {
    let device = controller_fixture(DeviceKind::Xbox);
    for saved_mode in [ControlsMode::Simple, ControlsMode::Advanced] {
        let mut original = settings_with_controller(&device);
        let profile = original.selected_profile_mut().unwrap();
        profile.mode = saved_mode;
        profile.keyboard_overrides = vec![
            ActionBinding {
                action: "kick".into(),
                bindings: vec![PhysicalBinding::Key("F7".into())],
            },
            ActionBinding {
                action: "movement_x".into(),
                bindings: vec![PhysicalBinding::DigitalAxis {
                    negative: Some("F8".into()),
                    positive: Some("KeyL".into()),
                }],
            },
        ];
        let preserved_base = profile.base_mapping.clone();
        let preserved_overrides = profile.keyboard_overrides.clone();
        let mut loaded =
            GameSettings::from_json_bytes(&serde_json::to_vec(&original).unwrap()).unwrap();
        assert_eq!(loaded.controls_mode(), saved_mode);
        assert!(loaded.keyboard_actions.is_empty());
        let mut editor = ControlsEditor::new();
        for id in PLAYTEST_ACTION_IDS {
            assert_eq!(
                loaded.action_assignment(id, BindingSource::Keyboard),
                (Vec::new(), false)
            );
            let row = editor
                .advanced_rows(&loaded, ActionGroup::Application, Some(&device))
                .into_iter()
                .find(|row| row.target == BindingEditTarget::Advanced(id.into()))
                .unwrap();
            assert_eq!(row.keyboard, "Unassigned");
        }
        for mode in [ControlsMode::Simple, ControlsMode::Advanced] {
            editor.set_mode(&mut loaded, mode);
            let input =
                loaded.resolve_keyboard(InputContext::Overworld, &["F7".into(), "F8".into()]);
            assert!(input.applications.is_empty());
            if mode == ControlsMode::Advanced {
                assert_eq!(input.held, Ps2Button::Cross.bit());
                assert_eq!(input.sticks[0], -1.0);
            } else {
                assert_eq!(input.held, 0);
                assert_eq!(input.sticks, [0.0; 4]);
            }
            let profile = loaded.selected_profile().unwrap();
            assert_eq!(profile.base_mapping, preserved_base);
            for binding in &preserved_overrides {
                assert!(profile.keyboard_overrides.contains(binding));
            }
        }
        let reloaded =
            GameSettings::from_json_bytes(&serde_json::to_vec(&loaded).unwrap()).unwrap();
        assert_eq!(reloaded, loaded);
    }
}
#[test]
fn legacy_missing_playtest_rows_are_not_treated_as_explicit_shortcut_ownership() {
    let mut legacy = game_actions::keyboard_defaults();
    legacy.retain(|binding| !PLAYTEST_ACTION_IDS.contains(&binding.action.as_str()));
    game_actions::assign(
        &mut legacy,
        "kick",
        Some(PhysicalBinding::Key("F7".into())),
        false,
    )
    .unwrap();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "binding_version": 2,
        "keyboard_actions": legacy
    }))
    .unwrap();
    let mut loaded = GameSettings::from_json_bytes(&bytes).unwrap();
    assert_eq!(loaded.keyboard_mode, ControlsMode::Advanced);
    assert_eq!(
        loaded.action_assignment("toggle_playtest", BindingSource::Keyboard),
        (Vec::new(), false)
    );
    let input = loaded.resolve_keyboard(InputContext::Overworld, &["F7".into()]);
    assert_eq!(input.held, Ps2Button::Cross.bit());
    assert!(input.applications.is_empty());
    loaded.keyboard_mode = ControlsMode::Simple;
    assert!(
        loaded
            .resolve_keyboard(InputContext::Overworld, &["F7".into()])
            .applications
            .is_empty()
    );
}
#[test]
fn explicitly_saved_playtest_bindings_are_preserved_when_loading_custom_pad_keys() {
    let mut original = GameSettings {
        keyboard_mode: ControlsMode::Advanced,
        keyboard_actions: vec![ActionBinding {
            action: "toggle_playtest".into(),
            bindings: vec![PhysicalBinding::Key("F10".into())],
        }],
        ..Default::default()
    };
    original
        .keyboard_base
        .as_mut()
        .unwrap()
        .assign(
            Ps2Target::Button(Ps2Button::Cross),
            BindingSource::Keyboard,
            Some(PhysicalBinding::Key("F7".into())),
        )
        .unwrap();
    let loaded = GameSettings::from_json_bytes(&serde_json::to_vec(&original).unwrap()).unwrap();
    assert_eq!(loaded, original);
    assert_eq!(
        loaded
            .resolve_keyboard(InputContext::Overworld, &["F10".into()])
            .applications,
        vec![game_actions::ApplicationAction::TogglePlaytest]
    );
    let input = loaded.resolve_keyboard(InputContext::Overworld, &["F7".into()]);
    assert_eq!(input.held, Ps2Button::Cross.bit());
    assert!(input.applications.is_empty());
}
#[test]
fn controller_base_uses_reported_layout_and_continuous_trigger_pressure() {
    for kind in [
        DeviceKind::Xbox,
        DeviceKind::DualShock4,
        DeviceKind::DualSense,
    ] {
        let mut device = controller_fixture(kind);
        let settings = settings_with_controller(&device);
        let cross = if kind == DeviceKind::Xbox { 0 } else { 1 };
        device.buttons[cross] = true;
        let right_y = if kind == DeviceKind::Xbox { 3 } else { 5 };
        device.axes[right_y] = -1.0;
        let left_trigger = if kind == DeviceKind::Xbox { 4 } else { 3 };
        device.axes[left_trigger] = -0.9;
        for context in [
            InputContext::Overworld,
            InputContext::Menus,
            InputContext::DialogueEvents,
            InputContext::DebugEntry,
        ] {
            let resolved =
                settings.resolve_controller(context, &device.buttons, &device.axes, &device.hats);
            assert_eq!(resolved.held, Ps2Button::Cross.bit());
            assert_eq!(resolved.sticks[3], -1.0);
            assert_eq!(resolved.pressure[6], 255);
            assert!(resolved.pressure[10] > 0);
        }
    }
}
#[test]
fn modes_retain_overrides_and_simple_edits_update_only_inherited_actions() {
    let device = controller_fixture(DeviceKind::Xbox);
    let mut settings = settings_with_controller(&device);
    let mut editor = ControlsEditor::new();
    assert!(editor.set_mode(&mut settings, ControlsMode::Advanced));
    assert!(editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("kick".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyV".into())),
        false
    ));
    let custom = settings
        .selected_profile()
        .unwrap()
        .keyboard_overrides
        .clone();
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyV".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyZ".into()])
            .held,
        0
    );
    assert!(editor.set_mode(&mut settings, ControlsMode::Simple));
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyV".into()])
            .held,
        0
    );
    assert!(editor.assign(
        &mut settings,
        BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyC".into())),
        false
    ));
    assert_eq!(
        settings.action_assignment("menu_confirm", BindingSource::Keyboard),
        (vec![PhysicalBinding::Key("KeyC".into())], true)
    );
    assert_eq!(
        settings.action_assignment("kick", BindingSource::Keyboard),
        (vec![PhysicalBinding::Key("KeyV".into())], false)
    );
    assert_eq!(
        settings.selected_profile().unwrap().keyboard_overrides,
        custom
    );
    assert!(editor.set_mode(&mut settings, ControlsMode::Advanced));
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyV".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Menus, &["KeyC".into()])
            .held,
        Ps2Button::Cross.bit()
    );
}
#[test]
fn advanced_multiple_bindings_conflict_replacement_and_inheritance_are_contextual() {
    let mut settings = GameSettings::default();
    let mut editor = ControlsEditor::new();
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    let target = BindingEditTarget::Advanced("kick".into());
    assert!(editor.assign(
        &mut settings,
        target.clone(),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyV".into())),
        false
    ));
    assert!(editor.assign(
        &mut settings,
        target.clone(),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyB".into())),
        true
    ));
    assert_eq!(
        settings
            .action_assignment("kick", BindingSource::Keyboard)
            .0
            .len(),
        2
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyV".into(), "KeyB".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert!(!editor.assign(
        &mut settings,
        target,
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyX".into())),
        false
    ));
    assert_eq!(
        editor.pending_conflict().unwrap().conflicts,
        vec![BindingEditTarget::Advanced("interact".into())]
    );
    assert!(editor.resolve_conflict(&mut settings, true));
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyX".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Menus, &["KeyX".into()])
            .held,
        Ps2Button::Circle.bit()
    );
    assert!(
        !settings
            .action_assignment("interact", BindingSource::Keyboard)
            .1
    );
    assert!(editor.inherit(&mut settings, "kick", BindingSource::Keyboard));
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyZ".into()])
            .held,
        Ps2Button::Cross.bit()
    );
}
#[test]
fn group_and_mode_resets_preserve_the_other_mapping_layer() {
    let device = controller_fixture(DeviceKind::Xbox);
    let mut settings = settings_with_controller(&device);
    let mut editor = ControlsEditor::new();
    editor.assign(
        &mut settings,
        BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyC".into())),
        false,
    );
    let base = settings.controls_base().cloned();
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("kick".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyV".into())),
        false,
    );
    editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("menu_confirm".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyB".into())),
        false,
    );
    editor.reset_group(&mut settings, ActionGroup::Overworld);
    assert!(
        settings
            .action_assignment("kick", BindingSource::Keyboard)
            .1
    );
    assert!(
        !settings
            .action_assignment("menu_confirm", BindingSource::Keyboard)
            .1
    );
    assert_eq!(settings.controls_base().cloned(), base);
    let advanced = settings
        .selected_profile()
        .unwrap()
        .keyboard_overrides
        .clone();
    editor.set_mode(&mut settings, ControlsMode::Simple);
    editor.reset_current_mode(&mut settings, Some(&device));
    assert_eq!(
        settings.selected_profile().unwrap().keyboard_overrides,
        advanced
    );
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    settings.reset_current_controls_mode();
    assert!(
        settings
            .selected_profile()
            .unwrap()
            .keyboard_overrides
            .is_empty()
    );
    assert!(settings.controls_base().is_some());
}
#[test]
fn legacy_custom_contexts_migrate_without_inventing_a_missing_base() {
    let mut profile = ControllerProfile::unmapped("legacy".into());
    profile.base_mapping = None;
    profile.actions = Some(vec![ActionBinding {
        action: "kick".into(),
        bindings: vec![PhysicalBinding::Button(42)],
    }]);
    let old = serde_json::json!({"binding_version":2,"selected_device":"legacy","profiles":[profile],"keyboard_actions":game_actions::keyboard_defaults()});
    let loaded = GameSettings::from_json_bytes(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(loaded.controls_mode(), ControlsMode::Advanced);
    assert!(loaded.controls_base().is_none());
    assert_eq!(
        loaded
            .resolve_keyboard(InputContext::Overworld, &["KeyZ".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert_eq!(
        loaded
            .resolve_keyboard(InputContext::Overworld, &["KeyJ".into()])
            .sticks,
        [0.0; 4]
    );
    let mut buttons = vec![false; 128];
    buttons[42] = true;
    assert_eq!(
        loaded
            .resolve_controller(InputContext::Overworld, &buttons, &[], &[])
            .held,
        Ps2Button::Cross.bit()
    );
    let mut draft = loaded.clone();
    let mut editor = ControlsEditor::new();
    let _rows = editor.advanced_rows(&draft, ActionGroup::Overworld, None);
    assert_eq!(draft, loaded);
    assert!(!editor.set_mode(&mut draft, ControlsMode::Simple));
    assert_eq!(draft, loaded);
    editor.choose_base_preset(&mut draft, None);
    assert!(editor.set_mode(&mut draft, ControlsMode::Simple));
    editor.set_mode(&mut draft, ControlsMode::Advanced);
    assert_eq!(
        draft
            .resolve_controller(InputContext::Overworld, &buttons, &[], &[])
            .held,
        Ps2Button::Cross.bit()
    );
}
#[test]
fn current_mapping_layers_round_trip_and_keyboard_customization_is_profile_specific() {
    let device = controller_fixture(DeviceKind::DualSense);
    let mut settings = settings_with_controller(&device);
    let mut editor = ControlsEditor::new();
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("kick".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyV".into())),
        false,
    );
    let bytes = serde_json::to_vec(&settings).unwrap();
    let loaded = GameSettings::from_json_bytes(&bytes).unwrap();
    assert_eq!(loaded, settings);
    editor.select_device(&mut settings, None);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyZ".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyV".into()])
            .held,
        0
    );
    editor.select_device(&mut settings, Some(&device));
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyV".into()])
            .held,
        Ps2Button::Cross.bit()
    );
}
#[test]
fn capture_requires_neutral_and_release_and_disconnect_never_commits_a_binding() {
    let mut device = controller_fixture(DeviceKind::Xbox);
    let mut settings = settings_with_controller(&device);
    let mut editor = ControlsEditor::new();
    let target = BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross));
    editor.begin_capture(target.clone(), BindingSource::Controller, false);
    device.buttons[0] = true;
    assert!(!editor.poll_capture(&mut settings, &[device.clone()]));
    assert!(editor.waiting_for_release());
    device.buttons[0] = false;
    editor.poll_capture(&mut settings, &[device.clone()]);
    device.buttons[0] = true;
    assert!(editor.poll_capture(&mut settings, &[device.clone()]));
    assert!(editor.waiting_for_release());
    assert!(!editor.poll_capture(&mut settings, &[device.clone()]));
    device.buttons[0] = false;
    editor.poll_capture(&mut settings, &[device.clone()]);
    assert!(!editor.waiting_for_release());
    let before = settings.clone();
    editor.begin_capture(target, BindingSource::Controller, false);
    device.connected = false;
    assert!(!editor.poll_capture(&mut settings, &[device]));
    assert!(!editor.capturing());
    assert_eq!(settings, before);
    assert!(editor.error.contains("disconnected"));
}
#[test]
fn held_keyboard_and_escape_capture_remain_recoverable() {
    let mut settings = GameSettings::default();
    let mut editor = ControlsEditor::new();
    let before = settings.clone();
    editor.observe_keys(&["KeyC".into()]);
    editor.begin_capture(
        BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)),
        BindingSource::Keyboard,
        false,
    );
    editor.poll_capture(&mut settings, &[]);
    assert!(!editor.capture_keyboard(&mut settings, "KeyC".into()));
    assert_eq!(settings, before);
    editor.observe_keys(&[]);
    editor.poll_capture(&mut settings, &[]);
    assert!(editor.capture_keyboard(&mut settings, "KeyC".into()));
    assert!(editor.waiting_for_release());
    editor.observe_keys(&[]);
    editor.poll_capture(&mut settings, &[]);
    let changed = settings.clone();
    editor.begin_capture(
        BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)),
        BindingSource::Keyboard,
        false,
    );
    editor.capture_keyboard(&mut settings, "Escape".into());
    assert!(!editor.capturing());
    assert_eq!(settings, changed);
    assert!(!editor.assign(
        &mut settings,
        BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Circle)),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("F1".into())),
        false
    ));
    assert!(editor.error.contains("reserved"));
}
#[test]
fn physical_labels_use_exposed_layout_never_the_assigned_ps2_target() {
    let xbox = controller_fixture(DeviceKind::Xbox);
    let ds4 = controller_fixture(DeviceKind::DualShock4);
    let ds = controller_fixture(DeviceKind::DualSense);
    assert_eq!(
        PhysicalBinding::Button(2).label_for_device(Some(&xbox)),
        "X"
    );
    assert_eq!(
        PhysicalBinding::Button(1).label_for_device(Some(&ds)),
        "Cross"
    );
    assert_eq!(
        PhysicalBinding::Button(8).label_for_device(Some(&ds4)),
        "Share"
    );
    assert_eq!(
        PhysicalBinding::Button(8).label_for_device(Some(&ds)),
        "Create"
    );
    assert_eq!(
        PhysicalBinding::Button(9).label_for_device(Some(&ds)),
        "Options"
    );
    assert_eq!(
        PhysicalBinding::Axis {
            index: 5,
            invert: false
        }
        .label_for_device(Some(&ds)),
        "Right Stick Vertical"
    );
    assert_eq!(
        PhysicalBinding::Axis {
            index: 3,
            invert: false
        }
        .label_for_device(Some(&ds)),
        "L2"
    );
    let generic = controller_fixture(DeviceKind::Generic);
    assert_eq!(
        PhysicalBinding::Button(7).label_for_device(Some(&generic)),
        "Button 7"
    );
    assert_eq!(
        PhysicalBinding::Hat {
            index: 2,
            direction: 9000
        }
        .label_for_device(Some(&generic)),
        "Hat 2 right"
    );
    let mut sparse = ds.clone();
    sparse.available_buttons = vec![42];
    sparse.available_axes = vec![7];
    assert_eq!(
        PhysicalBinding::Button(1).label_for_device(Some(&sparse)),
        "Button 1"
    );
    assert_eq!(
        PhysicalBinding::Axis {
            index: 3,
            invert: false
        }
        .label_for_device(Some(&sparse)),
        "Axis 3"
    );
    let mut settings = settings_with_controller(&xbox);
    let mut editor = ControlsEditor::new();
    assert!(!editor.assign(
        &mut settings,
        BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)),
        BindingSource::Controller,
        Some(PhysicalBinding::Button(2)),
        false
    ));
    editor.resolve_conflict(&mut settings, true);
    let cross = editor
        .simple_rows(&settings, Some(&xbox))
        .into_iter()
        .find(|r| r.target == BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)))
        .unwrap();
    assert_eq!(cross.controller, "X");
    assert_eq!(cross.label, "Cross");
}
#[test]
fn sony_trigger_capture_keeps_real_pressure_threshold_and_noise_is_ignored() {
    let mut device = controller_fixture(DeviceKind::DualShock4);
    let mut settings = settings_with_controller(&device);
    let mut editor = ControlsEditor::new();
    editor.begin_capture(
        BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::L2)),
        BindingSource::Controller,
        false,
    );
    editor.poll_capture(&mut settings, &[device.clone()]);
    device.axes[0] = 0.1;
    assert!(!editor.poll_capture(&mut settings, &[device.clone()]));
    device.buttons[6] = true;
    device.axes[3] = 0.4;
    assert!(editor.poll_capture(&mut settings, &[device.clone()]));
    assert_eq!(
        settings
            .controls_base()
            .unwrap()
            .binding(Ps2Target::Button(Ps2Button::L2), BindingSource::Controller),
        Some(PhysicalBinding::Trigger(3))
    );
}
#[test]
fn calibration_axis_override_is_applied_once_and_threshold_is_real() {
    let mut device = controller_fixture(DeviceKind::Xbox);
    let mut settings = settings_with_controller(&device);
    let mut editor = ControlsEditor::new();
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    assert!(editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("movement_y".into()),
        BindingSource::Controller,
        Some(PhysicalBinding::Axis {
            index: 6,
            invert: true
        }),
        false
    ));
    assert!(editor.set_calibration(&mut settings, 0.3, 0.2, 0.7));
    device.axes[0] = 0.4;
    device.axes[6] = 0.5;
    let result = settings.resolve_controller(
        InputContext::Overworld,
        &device.buttons,
        &device.axes,
        &device.hats,
    );
    let mut expected = [0.4, -0.5, 0.0, 0.0];
    game_actions::calibrate_sticks(&mut expected, 0.3);
    assert_eq!(result.sticks, expected);
    assert!(editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("field_l1".into()),
        BindingSource::Controller,
        Some(PhysicalBinding::AxisDirection {
            index: 7,
            positive: true
        }),
        false
    ));
    device.axes[7] = 0.65;
    assert_eq!(
        settings
            .resolve_controller(
                InputContext::Overworld,
                &device.buttons,
                &device.axes,
                &device.hats
            )
            .held
            & Ps2Button::L1.bit(),
        0
    );
    device.axes[7] = 0.8;
    assert_eq!(
        settings
            .resolve_controller(
                InputContext::Overworld,
                &device.buttons,
                &device.axes,
                &device.hats
            )
            .held
            & Ps2Button::L1.bit(),
        Ps2Button::L1.bit()
    );
    assert!(!editor.set_calibration(&mut settings, f32::NAN, 0.1, 0.5));
}
#[test]
fn generic_sparse_controls_offer_only_reported_slots_and_duplicate_names_are_distinguished() {
    let generic = controller_fixture(DeviceKind::Generic);
    let choices = physical_choices(&generic, false);
    assert!(choices.contains(&PhysicalBinding::Button(7)));
    assert!(!choices.contains(&PhysicalBinding::Button(0)));
    assert!(choices.contains(&PhysicalBinding::Hat {
        index: 2,
        direction: 0
    }));
    let analog = physical_choices(&generic, true);
    assert!(analog.contains(&PhysicalBinding::Axis {
        index: 5,
        invert: true
    }));
    assert!(!analog.contains(&PhysicalBinding::Axis {
        index: 1,
        invert: false
    }));
    let first = controller_fixture(DeviceKind::DualSense);
    let mut second = first.clone();
    second.id = "directinput:second-pad".into();
    assert_eq!(first.friendly_name(), "DualSense");
    assert_ne!(
        first.display_name(&[first.clone(), second.clone()]),
        second.display_name(&[first.clone(), second.clone()])
    );
}

#[test]
fn explicit_reselection_of_a_missing_profile_creates_it_and_preserves_keyboard_preferences() {
    let device = controller_fixture(DeviceKind::Xbox);
    let mut settings = GameSettings {
        selected_device: Some(device.id.clone()),
        keyboard_mode: ControlsMode::Advanced,
        keyboard_actions: vec![ActionBinding {
            action: "kick".into(),
            bindings: vec![PhysicalBinding::Key("KeyV".into())],
        }],
        ..Default::default()
    };
    let mut editor = ControlsEditor::new();
    let snapshot = settings.clone();
    let _rows = editor.simple_rows(&settings, Some(&device));
    assert_eq!(settings, snapshot);
    assert!(editor.select_device(&mut settings, Some(&device)));
    assert!(settings.selected_profile().is_some());
    assert_eq!(settings.controls_mode(), ControlsMode::Advanced);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyV".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    let mut missing = GameSettings {
        selected_device: Some("disconnected".into()),
        ..Default::default()
    };
    editor.choose_base_preset(&mut missing, None);
    assert!(missing.selected_profile().is_some());
}
#[test]
fn legacy_aliases_and_advanced_mode_are_preserved_without_view_conversion() {
    let mut profile = ControllerProfile::built_in("legacy-alias".into(), true, false);
    let cross = profile
        .buttons
        .iter_mut()
        .find(|b| b.target == Ps2Button::Cross)
        .unwrap();
    cross.hat_direction = Some(0);
    profile.actions = Some(game_actions::migrate_controller(&profile));
    let legacy = serde_json::json!({"binding_version":2,"selected_device":"legacy-alias","profiles":[profile],"keyboard_actions":game_actions::keyboard_defaults()});
    let settings = GameSettings::from_json_bytes(&serde_json::to_vec(&legacy).unwrap()).unwrap();
    assert_eq!(settings.controls_mode(), ControlsMode::Advanced);
    let (cross, inherited) = settings.action_assignment("kick", BindingSource::Controller);
    assert!(!inherited);
    assert_eq!(
        cross,
        vec![
            PhysicalBinding::Button(0),
            PhysicalBinding::Hat {
                index: 0,
                direction: 0
            }
        ]
    );
    assert_eq!(
        settings
            .resolve_controller(InputContext::Overworld, &[], &[], &[Some(0)])
            .held,
        Ps2Button::Up.bit() | Ps2Button::Cross.bit()
    );
    let mut editor = ControlsEditor::new();
    let snapshot = settings.clone();
    let mut draft = settings;
    for _ in 0..3 {
        let _ = editor.simple_rows(&draft, None);
        let _ = editor.advanced_rows(&draft, ActionGroup::Overworld, None);
    }
    assert_eq!(draft, snapshot);
    editor.set_mode(&mut draft, ControlsMode::Simple);
    editor.set_mode(&mut draft, ControlsMode::Advanced);
    assert_eq!(
        draft.action_assignment("kick", BindingSource::Controller).0,
        cross
    );
}
#[test]
fn resetting_application_defaults_replaces_conflicting_custom_actions_without_changing_base() {
    let mut settings = GameSettings::default();
    let mut editor = ControlsEditor::new();
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    let base = settings.controls_base().cloned();
    assert!(!editor.assign(
        &mut settings,
        BindingEditTarget::Advanced("kick".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("F1".into())),
        false
    ));
    editor.resolve_conflict(&mut settings, true);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["F1".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    editor.reset_group(&mut settings, ActionGroup::Application);
    let result = settings.resolve_keyboard(InputContext::Overworld, &["F1".into()]);
    assert_eq!(result.held, 0);
    assert_eq!(
        result.applications,
        vec![game_actions::ApplicationAction::Settings]
    );
    assert_eq!(settings.controls_base().cloned(), base);
}
#[test]
fn digital_axis_capture_preserves_opposite_key_and_replaces_only_conflicting_direction() {
    let mut settings = GameSettings::default();
    let mut editor = ControlsEditor::new();
    editor.set_mode(&mut settings, ControlsMode::Advanced);
    editor.begin_axis_key_capture("movement_x".into(), false);
    editor.observe_keys(&[]);
    editor.poll_capture(&mut settings, &[]);
    assert!(!editor.capture_keyboard(&mut settings, "KeyK".into()));
    assert_eq!(
        editor.pending_conflict().unwrap().conflicts,
        vec![BindingEditTarget::Advanced("movement_y".into())]
    );
    editor.resolve_conflict(&mut settings, true);
    assert_eq!(
        settings
            .action_assignment("movement_x", BindingSource::Keyboard)
            .0,
        vec![PhysicalBinding::DigitalAxis {
            negative: Some("KeyK".into()),
            positive: Some("KeyL".into())
        }]
    );
    assert_eq!(
        settings
            .action_assignment("movement_y", BindingSource::Keyboard)
            .0,
        vec![PhysicalBinding::DigitalAxis {
            negative: Some("KeyI".into()),
            positive: None
        }]
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyK".into(), "KeyL".into()])
            .sticks,
        [0.0; 4]
    );
}
#[test]
fn draft_validation_rejects_invalid_mapping_shapes_and_nonfinite_calibration() {
    let device = controller_fixture(DeviceKind::Xbox);
    let mut settings = settings_with_controller(&device);
    assert!(settings.validate().is_ok());
    settings.profiles[0].direction_threshold = f32::INFINITY;
    assert!(settings.validate().is_err());
    settings.profiles[0].direction_threshold = 0.5;
    settings.profiles[0].base_mapping.as_mut().unwrap().axes[0].target = Ps2Axis::LeftY;
    assert!(settings.validate().is_err());
}

#[test]
fn customized_legacy_keyboard_keeps_unassigned_sticks_and_context_overrides() {
    let mut legacy = game_actions::keyboard_defaults();
    game_actions::assign(
        &mut legacy,
        "kick",
        Some(PhysicalBinding::Key("KeyV".into())),
        false,
    )
    .unwrap();
    let old = serde_json::json!({"binding_version":2,"keyboard_actions":legacy});
    let settings = GameSettings::from_json_bytes(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(settings.controls_mode(), ControlsMode::Advanced);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyV".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
            .held,
        Ps2Button::Cross.bit()
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["KeyJ".into(), "Numpad6".into()])
            .sticks,
        [0.0; 4]
    );
}

#[test]
fn live_feedback_and_assignment_highlights_share_the_same_physical_labels() {
    let mut device = controller_fixture(DeviceKind::Xbox);
    let settings = settings_with_controller(&device);
    let mut editor = ControlsEditor::new();
    device.buttons[0] = true;
    device.axes[4] = 0.3;
    editor.observe_keys(&["KeyJ".into()]);
    let feedback = editor.pressed_inputs(&device);
    assert!(feedback.contains(&"A".into()));
    assert!(feedback.contains(&"LT - 65%".into()));
    assert_eq!(editor.pressed_keyboard_inputs(), vec!["J".to_owned()]);
    let rows = editor.simple_rows(&settings, Some(&device));
    let cross = rows
        .iter()
        .find(|row| row.target == BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)))
        .unwrap();
    assert_eq!(cross.controller, "A");
    assert!(cross.controller_active);
    assert!(!cross.keyboard_active);
    let left_x = rows
        .iter()
        .find(|row| row.target == BindingEditTarget::Simple(Ps2Target::Axis(Ps2Axis::LeftX)))
        .unwrap();
    assert!(left_x.keyboard_active);
    editor.observe_keys(&["KeyJ".into(), "KeyL".into()]);
    assert!(
        !editor
            .simple_rows(&settings, Some(&device))
            .iter()
            .find(|row| row.target == BindingEditTarget::Simple(Ps2Target::Axis(Ps2Axis::LeftX)))
            .unwrap()
            .keyboard_active
    );
    let mut first = controller_fixture(DeviceKind::DualSense);
    first.id = "first-common-suffix".into();
    let mut second = first.clone();
    second.id = "second-common-suffix".into();
    assert_ne!(
        first.display_name(&[first.clone(), second.clone()]),
        second.display_name(&[first.clone(), second.clone()])
    );
}

#[test]
fn generic_nonzero_axis_rest_does_not_trap_capture_or_accept_an_unmoved_axis() {
    let mut device = controller_fixture(DeviceKind::Generic);
    device.axes[5] = -1.0;
    let mut settings = settings_with_controller(&device);
    let mut editor = ControlsEditor::new();
    editor.require_release();
    editor.poll_capture(&mut settings, &[device.clone()]);
    assert!(!editor.waiting_for_release());
    editor.begin_capture(
        BindingEditTarget::Simple(Ps2Target::Axis(Ps2Axis::RightY)),
        BindingSource::Controller,
        false,
    );
    editor.poll_capture(&mut settings, &[device.clone()]);
    assert!(!editor.poll_capture(&mut settings, &[device.clone()]));
    assert!(editor.capturing());
    device.axes[5] = 1.0;
    assert!(editor.poll_capture(&mut settings, &[device.clone()]));
    assert!(editor.waiting_for_release());
    device.axes[5] = -1.0;
    editor.poll_capture(&mut settings, &[device.clone()]);
    assert!(!editor.waiting_for_release());
    editor.begin_capture(
        BindingEditTarget::Simple(Ps2Target::Button(Ps2Button::Cross)),
        BindingSource::Keyboard,
        false,
    );
    editor.poll_capture(&mut settings, &[device.clone()]);
    assert!(editor.capture_keyboard(&mut settings, "KeyC".into()));
}
