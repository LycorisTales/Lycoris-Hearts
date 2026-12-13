use super::*;
#[test]
fn action_profile_round_trip_and_section_reset() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "lycoris-action-profile-{}.json",
        std::process::id()
    ));
    let mut profile = ControllerProfile::built_in("custom-device".into(), PadLayout::Xbox);
    profile
        .buttons
        .iter_mut()
        .find(|b| b.target == Ps2Button::Circle)
        .unwrap()
        .button = Some(42);
    profile.axes[0].invert = true;
    profile.stick_deadzone = 0.31;
    profile.trigger_deadzone = 0.23;
    profile.base_mapping = Ps2Mapping::from_legacy(&profile);
    let saved = GameSettings {
        selected_device: Some("custom-device".into()),
        profiles: vec![profile],
        ..GameSettings::default()
    };
    fs::write(&path, serde_json::to_vec(&saved).map_err(io::Error::other)?)?;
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
        BindingEditTarget::Advanced("save_state".into()),
        BindingSource::Keyboard,
        Some(PhysicalBinding::Key("KeyZ".into())),
        false,
    );
    editor.resolve_conflict(&mut settings, true);
    editor.reset_group(&mut settings, ActionGroup::Overworld);
    assert!(
        settings
            .action_assignment("save_state", BindingSource::Keyboard)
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
/// A file saved while F1 Settings existed loads without its shortcut row.
#[test]
fn a_removed_settings_shortcut_is_dropped_on_load() {
    let mut old = GameSettings::default();
    old.keyboard_actions.push(game_actions::ActionBinding {
        action: "settings".into(),
        bindings: vec![PhysicalBinding::Key("F2".into())],
    });
    let loaded = GameSettings::from_json_bytes(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(
        loaded
            .keyboard_actions
            .iter()
            .all(|binding| binding.action != "settings")
    );
    assert!(
        loaded
            .resolve_keyboard(InputContext::Overworld, &["F2".into()])
            .applications
            .is_empty()
    );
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
        let profile = ControllerProfile::built_in(
            "recognized".into(),
            if xbox {
                PadLayout::Xbox
            } else {
                PadLayout::Sony
            },
        );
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
    let profile = ControllerProfile::built_in("sony".into(), PadLayout::Sony);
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
fn controller_fixture(kind: DeviceKind) -> ControllerDeviceView {
    let (id, name, axes, buttons) = match kind {
        DeviceKind::Xbox => (
            "xinput:0",
            "XInput Controller 1",
            vec![0, 1, 2, 3, 4, 5],
            (0..10).collect(),
        ),
        DeviceKind::DualShock4 => (
            "directinput:ds4",
            "Wireless Controller",
            vec![0, 1, 2, 3, 4, 5],
            (0..14).collect(),
        ),
        DeviceKind::DualSense => (
            "directinput:dualsense",
            "Wireless Controller",
            vec![0, 1, 2, 3, 4, 5],
            (0..15).collect(),
        ),
        DeviceKind::SwitchPro => (
            "directinput:pro",
            "Wireless Gamepad",
            vec![0, 1, 3, 4],
            (0..16).collect(),
        ),
        DeviceKind::Switch2Pro => (
            "hid:switch2",
            "Switch 2 Pro Controller",
            vec![0, 1, 3, 4],
            (0..17).collect(),
        ),
        DeviceKind::Generic => ("directinput:sparse", "Custom Pad", vec![0, 5], vec![7]),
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
fn unknown_controllers_start_on_the_common_directinput_layout() {
    let device = controller_fixture(DeviceKind::Generic);
    let mut settings = GameSettings::default();
    let mut editor = ControlsEditor::new();
    assert!(editor.restore_controls_defaults(&mut settings, std::slice::from_ref(&device)));
    assert_eq!(settings.controls_mode(), ControlsMode::Simple);
    let mut raw_buttons = device.buttons.clone();
    raw_buttons[7] = true;
    let input = settings.resolve_controller(
        InputContext::Menus,
        &raw_buttons,
        &[1.0, 0.0, 0.0, 0.0, 0.0, -1.0],
        &[None, None, Some(0)],
    );
    // Button 7 is R2, the only hat is the D-pad, X is the left stick, and a
    // lone Rz is no right stick.
    assert_eq!(input.held, Ps2Button::R2.bit() | Ps2Button::Up.bit());
    assert!(input.sticks[0] > 0.9);
    assert_eq!(input.sticks[1..], [0.0; 3]);
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Menus, &["KeyZ".into()])
            .held,
        Ps2Button::Cross.bit()
    );

    for (axes, right) in [(vec![0, 1, 2, 5], [2, 5]), (vec![0, 1, 2, 3, 4], [3, 4])] {
        let device = ControllerDeviceView {
            available_axes: axes,
            available_buttons: (0..12).collect(),
            available_hats: vec![0],
            ..device.clone()
        };
        let profile = ControllerProfile::for_device(&device);
        let mut buttons = vec![false; 12];
        buttons[1] = true;
        assert!(profile.mapped_button_down(Ps2Button::Cross, &buttons, &[], &[None]));
        let mut raw = vec![0.0; 6];
        raw[right[0]] = 1.0;
        raw[right[1]] = -1.0;
        assert_eq!(profile.raw_axis_value(Ps2Axis::RightX, &raw), 1.0);
        assert_eq!(profile.raw_axis_value(Ps2Axis::RightY, &raw), -1.0);
        // Unknown axes never act as analog triggers.
        assert!(profile.buttons.iter().all(|b| b.trigger_axis.is_none()));
    }
}
#[test]
fn switch_pro_faces_follow_their_positions() {
    for kind in [DeviceKind::SwitchPro, DeviceKind::Switch2Pro] {
        switch_pro_faces(kind);
    }
}
fn switch_pro_faces(kind: DeviceKind) {
    let device = controller_fixture(kind);
    let profile = ControllerProfile::for_device(&device);
    let mut buttons = vec![false; 16];
    for (index, target) in [
        (0, Ps2Button::Cross),
        (1, Ps2Button::Circle),
        (2, Ps2Button::Square),
        (3, Ps2Button::Triangle),
        (6, Ps2Button::L2),
        (9, Ps2Button::Start),
    ] {
        buttons.fill(false);
        buttons[index] = true;
        assert!(profile.mapped_button_down(target, &buttons, &[], &[None]));
    }
    let raw = [0.0, 0.0, 0.0, 0.5, -0.5, 0.0];
    assert_eq!(profile.raw_axis_value(Ps2Axis::RightX, &raw), 0.5);
    assert_eq!(profile.raw_axis_value(Ps2Axis::RightY, &raw), -0.5);
    assert!(profile.mapped_button_down(Ps2Button::Down, &[], &[], &[Some(18000)]));
}
#[test]
fn a_saved_profile_that_reads_no_controller_takes_the_pads_layout() {
    let device = controller_fixture(DeviceKind::SwitchPro);
    let mut settings = GameSettings {
        selected_device: Some(device.id.clone()),
        profiles: vec![ControllerProfile::unmapped(device.id.clone())],
        controls_initialized: true,
        ..Default::default()
    };
    settings.profiles[0].stick_deadzone = 0.3;
    settings.profiles[0]
        .base_mapping
        .as_mut()
        .unwrap()
        .buttons
        .iter_mut()
        .find(|row| row.target == Ps2Button::Cross)
        .unwrap()
        .keyboard = Some("KeyC".into());
    assert!(settings.needs_controller_setup(std::slice::from_ref(&device)));
    assert!(!settings.needs_controller_setup(&[]));
    assert!(settings.initialize_connected_controller(std::slice::from_ref(&device)));
    let profile = settings.selected_profile().unwrap();
    assert!(profile.reads_controller());
    assert_eq!(profile.stick_deadzone, 0.3);
    let expected = ControllerProfile::for_device(&device);
    let base = profile.base_mapping.as_ref().unwrap();
    let cross = base
        .buttons
        .iter()
        .find(|row| row.target == Ps2Button::Cross)
        .unwrap();
    assert_eq!(cross.keyboard.as_deref(), Some("KeyC"));
    assert_eq!(cross.controller, Some(PhysicalBinding::Button(0)));
    for (row, from) in base.axes.iter().zip(&expected.base_mapping.unwrap().axes) {
        assert_eq!(row.controller, from.controller);
    }
    let settled = settings.clone();
    assert!(!settings.needs_controller_setup(std::slice::from_ref(&device)));
    assert!(!settings.initialize_connected_controller(std::slice::from_ref(&device)));
    assert_eq!(settings, settled);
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
    // Settings is Camp → Config only in a game; F1 opens nothing.
    assert!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["F1".into()])
            .applications
            .is_empty()
    );
    assert_eq!(
        settings
            .resolve_keyboard(InputContext::Overworld, &["F5".into()])
            .applications,
        vec![game_actions::ApplicationAction::SaveState]
    );
    assert_eq!(Ps2Target::all().len(), 28);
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

/// Games that loaded go first in the recent list, each once, at most
/// `RECENT_SOURCES`; a settings file from before the list reads as empty.
#[test]
fn recent_sources_keep_the_newest_once_each() {
    let mut settings = GameSettings::default();
    for index in 0..8 {
        settings.note_recent_source(Path::new(&format!("game{index}.iso")));
    }
    settings.note_recent_source(Path::new("game5.iso"));
    let names: Vec<_> = settings
        .recent_sources
        .iter()
        .map(|path| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        names,
        [
            "game5.iso",
            "game7.iso",
            "game6.iso",
            "game4.iso",
            "game3.iso",
            "game2.iso"
        ]
    );
    // A relative path and its full form are one game, kept as the full form.
    let full = match std::path::absolute("game7.iso") {
        Ok(full) => full,
        Err(error) => panic!("{error}"),
    };
    settings.note_recent_source(&full);
    assert_eq!(settings.recent_sources[0], full);
    assert_eq!(
        settings
            .recent_sources
            .iter()
            .filter(|path| path.ends_with("game7.iso"))
            .count(),
        1
    );
    let old: GameSettings = match serde_json::from_str("{}") {
        Ok(settings) => settings,
        Err(error) => panic!("{error}"),
    };
    assert!(old.recent_sources.is_empty());
}
#[test]
fn forgetting_an_absolute_row_also_clears_a_relative_boot_path() -> io::Result<()> {
    let path = Path::new("game_iso/game.iso");
    let mut settings = GameSettings {
        boot_source: Some(path.to_owned()),
        recent_sources: vec![path.to_owned(), std::path::absolute(path)?],
        ..GameSettings::default()
    };
    let row = settings.recent_games().remove(0);
    settings.forget_recent_source(&row);
    assert!(settings.recent_sources.is_empty());
    assert!(settings.boot_source.is_none());
    Ok(())
}

fn keyboard_both_ways(
    cache: &mut KeyboardResolution,
    settings: &GameSettings,
    context: InputContext,
    keys: &[String],
) -> game_actions::ResolvedInput {
    let direct = settings.resolve_keyboard(context, keys);
    assert_eq!(cache.resolve(settings, context, keys), &direct);
    direct
}
#[test]
fn keyboard_resolution_keeps_its_result_until_an_input_changes() {
    let cross = Ps2Button::Cross.bit();
    let z = vec![String::from("KeyZ")];
    let f7 = vec![String::from("F7")];
    let mut settings = GameSettings::default();
    let mut cache = KeyboardResolution::default();
    let first = keyboard_both_ways(&mut cache, &settings, InputContext::Overworld, &z);
    assert_eq!(first.held & cross, cross);
    // Unchanged inputs return the stored result without resolving again.
    cache.output.held = 0x5a5a;
    assert_eq!(
        cache.resolve(&settings, InputContext::Overworld, &z).held,
        0x5a5a
    );
    assert_eq!(
        keyboard_both_ways(&mut cache, &settings, InputContext::Overworld, &[]).held,
        0
    );
    keyboard_both_ways(&mut cache, &settings, InputContext::Menus, &z);
    // A remap that leaves the revision alone still counts.
    let revision = settings.binding_revision;
    settings
        .keyboard_base
        .as_mut()
        .unwrap()
        .buttons
        .iter_mut()
        .find(|row| row.target == Ps2Button::Cross)
        .unwrap()
        .keyboard = Some("KeyP".into());
    assert_eq!(settings.binding_revision, revision);
    assert_eq!(
        keyboard_both_ways(&mut cache, &settings, InputContext::Menus, &z).held & cross,
        0
    );
    // The selected controller's keyboard columns replace the global ones.
    settings
        .profiles
        .push(ControllerProfile::unmapped("pad".into()));
    settings.selected_device = Some("pad".into());
    assert_eq!(
        keyboard_both_ways(&mut cache, &settings, InputContext::Menus, &z).held & cross,
        cross
    );
    settings.selected_device = None;
    assert_eq!(
        keyboard_both_ways(&mut cache, &settings, InputContext::Menus, &z).held & cross,
        0
    );
    // Mode and override edits.
    assert_eq!(
        keyboard_both_ways(&mut cache, &settings, InputContext::Overworld, &f7).applications,
        vec![game_actions::ApplicationAction::TogglePlaytest]
    );
    settings.keyboard_mode = ControlsMode::Advanced;
    keyboard_both_ways(&mut cache, &settings, InputContext::Overworld, &f7);
    settings.keyboard_actions.push(ActionBinding {
        action: "toggle_playtest".into(),
        bindings: Vec::new(),
    });
    assert!(
        keyboard_both_ways(&mut cache, &settings, InputContext::Overworld, &f7)
            .applications
            .is_empty()
    );
}
#[test]
fn application_rows_match_the_inherited_application_actions() {
    for source in [BindingSource::Keyboard, BindingSource::Controller] {
        let inherited: Vec<_> = inherited_actions(None, source)
            .into_iter()
            .filter(|a| game_actions::action(&a.action).is_some_and(|a| a.application.is_some()))
            .collect();
        assert_eq!(application_rows(source), inherited);
    }
}
