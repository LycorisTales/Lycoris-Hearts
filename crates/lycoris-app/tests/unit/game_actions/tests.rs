use super::*;
#[test]
fn modal_focus_disconnect_and_rebind_gate_require_release() {
    let mut gate = InputReleaseGate::default();
    assert!(gate.observe(16384, 0, [0.0; 4]));
    // Every lifecycle owner uses block(); holding the old confirm must not kick.
    for _transition in ["focus loss", "disconnect", "rebind", "pause"] {
        gate.block();
        assert!(!gate.observe(16384, 0, [0.0; 4]));
        assert!(!gate.observe(0, 16384, [0.0; 4]));
        assert!(!gate.observe(0, 0, [1.0, 0.0, 0.0, 0.0]));
        assert!(!gate.observe(0, 0, [0.0; 4]));
        assert!(gate.observe(0, 16384, [0.0; 4]));
    }
}
#[test]
fn held_stick_and_direction_resume_across_area_and_dialogue_contexts() {
    let profile = ControllerProfile::built_in("held-stick".into(), true, false);
    let bindings = profile.action_bindings();
    let axes = [0.6, -0.8, 0.0, 0.0, -1.0, -1.0];
    let keys = keyboard_defaults();
    let mut gate = InputReleaseGate::default();
    let baseline = resolve(
        InputContext::Overworld,
        &bindings,
        &[],
        &[],
        &axes,
        &[],
        0.15,
        0.1,
    )
    .sticks;
    for context in [
        InputContext::DialogueEvents,
        InputContext::Overworld,
        InputContext::Menus,
        InputContext::DialogueEvents,
        InputContext::Overworld,
    ] {
        gate.context_changed(16, 16);
        let controller = resolve(context, &bindings, &[], &[], &axes, &[], 0.15, 0.1);
        let keyboard = resolve(
            context,
            &keys,
            &["ArrowUp".into()],
            &[],
            &[],
            &[],
            0.15,
            0.1,
        );
        assert!(gate.allows_movement());
        assert_eq!(controller.sticks, baseline);
        assert_eq!(gate.filter_held(keyboard.held), 16);
        gate.observe(keyboard.held, controller.held, controller.sticks);
        assert!(
            gate.allows(),
            "held movement must not prevent action rearming"
        );
    }
}
#[test]
fn unchanged_native_buttons_continue_but_remapped_bindings_require_release() {
    let mut gate = InputReleaseGate::default();
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    pad.sample(true, 8192, [128; 4], [0; 12]);
    // The same held Circle must reach the script after its first yield;
    // changing Overworld -> Dialogue is not a physical release/press.
    gate.context_changed(8192, 8192);
    pad.sample(true, gate.filter_held(8192), [128; 4], [0; 12]);
    assert_eq!((pad.held, pad.pressed, pad.released), (8192, 0, 0));
    gate.controller_context_changed(8192, 8192);
    assert_eq!(gate.filter_controller_held(8192), 8192);
    // A custom binding changing Circle -> Cross must not create a kick.
    gate.context_changed(16 | 8192, 16 | 16384);
    for _ in 0..3 {
        assert!(gate.allows_movement());
        assert_eq!(gate.filter_held(16 | 16384), 16);
        assert_eq!(
            gate.filter_controller_held(16384),
            16384,
            "a remapped keyboard binding must not block another device"
        );
        gate.observe(16 | 16384, 0, [0.5, -1.0, 0.0, 0.0]);
    }
    gate.context_changed(16 | 16384, 16 | 16384);
    assert_eq!(gate.filter_held(16 | 16384), 16);
    gate.observe(16, 0, [0.5, -1.0, 0.0, 0.0]);
    assert_eq!(gate.filter_held(16 | 16384), 16 | 16384);
    gate.controller_context_changed(8192, 16384);
    assert_eq!(gate.filter_controller_held(16384), 0);
    gate.observe(16384, 0, [0.; 4]);
    assert_eq!(gate.filter_controller_held(16384), 16384);
    gate.block();
    gate.context_changed(0, 0);
    assert!(
        !gate.allows_movement(),
        "a modal change must not bypass a device/focus flush"
    );
    gate.observe(0, 0, [0.5, -1.0, 0.0, 0.0]);
    assert!(!gate.allows());
    gate.observe(0, 0, [0.0; 4]);
    assert!(gate.allows());
}
#[test]
fn native_defaults_and_context_isolation() {
    let keys = keyboard_defaults();
    assert_eq!(
        resolve(
            InputContext::Overworld,
            &keys,
            &["KeyX".into()],
            &[],
            &[],
            &[],
            0.15,
            0.1
        )
        .held,
        8192
    );
    assert_eq!(
        resolve(
            InputContext::Overworld,
            &keys,
            &["KeyZ".into()],
            &[],
            &[],
            &[],
            0.15,
            0.1
        )
        .held,
        16384
    );
    let mut custom = keys.clone();
    assign(
        &mut custom,
        "kick",
        Some(PhysicalBinding::Key("KeyK".into())),
        false,
    )
    .unwrap();
    assert_eq!(
        resolve(
            InputContext::Menus,
            &custom,
            &["KeyK".into()],
            &[],
            &[],
            &[],
            0.15,
            0.1
        )
        .held,
        0
    );
    assert_eq!(
        resolve(
            InputContext::Menus,
            &custom,
            &["KeyZ".into()],
            &[],
            &[],
            &[],
            0.15,
            0.1
        )
        .held,
        16384
    );
    for (xbox, sony, cross, circle) in [(true, false, 0, 1), (false, true, 1, 2)] {
        let profile = ControllerProfile::built_in("device".into(), xbox, sony);
        let bindings = migrate_controller(&profile);
        let mut buttons = [false; 12];
        buttons[cross] = true;
        assert_eq!(
            resolve(
                InputContext::Overworld,
                &bindings,
                &[],
                &buttons,
                &[],
                &[],
                0.15,
                0.1
            )
            .held,
            16384
        );
        buttons[cross] = false;
        buttons[circle] = true;
        assert_eq!(
            resolve(
                InputContext::Overworld,
                &bindings,
                &[],
                &buttons,
                &[],
                &[],
                0.15,
                0.1
            )
            .held,
            8192
        );
    }
}
#[test]
fn custom_legacy_mapping_migrates_all_contexts_and_calibration() {
    let mut profile = ControllerProfile::built_in("custom".into(), true, false);
    profile
        .buttons
        .iter_mut()
        .find(|b| b.target == Ps2Button::Cross)
        .unwrap()
        .button = Some(12);
    profile.axes[0].axis = Some(6);
    profile.axes[0].invert = true;
    profile.stick_deadzone = 0.27;
    let bindings = migrate_controller(&profile);
    let mut buttons = [false; 13];
    buttons[12] = true;
    for context in [
        InputContext::Overworld,
        InputContext::Menus,
        InputContext::DialogueEvents,
        InputContext::DebugEntry,
    ] {
        assert_eq!(
            resolve(
                context,
                &bindings,
                &[],
                &buttons,
                &[],
                &[],
                profile.stick_deadzone,
                profile.trigger_deadzone
            )
            .held,
            16384
        );
    }
    let axes = [0.0, 0.0, 0.0, 0.0, -1.0, -1.0, 0.8];
    let output = resolve(
        InputContext::Overworld,
        &bindings,
        &[],
        &[],
        &axes,
        &[],
        profile.stick_deadzone,
        profile.trigger_deadzone,
    );
    assert_eq!(
        &output.sticks[..2],
        &profile.stick_pair(Ps2Axis::LeftX, Ps2Axis::LeftY, &axes)
    );
    let json = serde_json::to_string(&bindings).unwrap();
    assert_eq!(
        bindings,
        serde_json::from_str::<Vec<ActionBinding>>(&json).unwrap()
    );
}
#[test]
fn conflicts_require_explicit_replacement_and_allow_other_contexts() {
    let mut bindings = keyboard_defaults();
    let original = bindings.clone();
    let key = Some(PhysicalBinding::Key("KeyX".into()));
    assert_eq!(
        assign(&mut bindings, "kick", key.clone(), false),
        Err(vec!["interact".into()])
    );
    assert_eq!(bindings, original);
    assign(&mut bindings, "kick", key, true).unwrap();
    assert!(
        bindings
            .iter()
            .find(|b| b.action == "interact")
            .unwrap()
            .bindings
            .is_empty()
    );
    assert!(
        !bindings
            .iter()
            .find(|b| b.action == "menu_cancel")
            .unwrap()
            .bindings
            .is_empty()
    );
    assert!(
        assign(
            &mut bindings,
            "settings",
            Some(PhysicalBinding::Key("KeyX".into())),
            false
        )
        .is_err()
    );
    assign(&mut bindings, "kick", None, false).unwrap();
    assert!(
        bindings
            .iter()
            .find(|b| b.action == "kick")
            .unwrap()
            .bindings
            .is_empty()
    );
}
