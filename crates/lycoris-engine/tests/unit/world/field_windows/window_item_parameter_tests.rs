use super::resolve_window_item_parameter;
use crate::{event_values::ScriptValues, message::WindowParam};

#[test]
fn full_key_bank_keeps_the_mandatory_reward_pending() -> std::io::Result<()> {
    use crate::{
        accuracy::AccuracyPolicy,
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
        inventory::ItemInfo,
        message::{
            event_item_replace::Phase,
            window::{Overlay, message},
            window_camp::CAMP_RESULT_RUNNING,
        },
        pad::{cancel_button, confirm_button},
        world::{NoAssets, PlaybackPolicy, World},
    };
    use lycoris_core::GameBuild;
    let mut bytes = vec![0; ITEM_PARAMETER_BYTES];
    for item in 1..=11 {
        bytes[item * 28 + 0x14] = 0x90;
        bytes[item * 28 + 0x15] = 1;
    }
    // An ordinary discardable row exists, but it cannot take a key.
    bytes[823 * 28 + 0x14] = 0x70;
    bytes[823 * 28 + 0x15] = 0xd6;
    let mut seed = SessionSeed::blank(GameBuild::Usa, "key-overflow".into(), bytes.into())?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let inv = &mut ready.state.people.get_mut(1).unwrap().inventory;
    inv.first = std::array::from_fn(|i| ItemInfo([i as u8 + 1, 0, 1, 0]));
    inv.second[0] = ItemInfo([0x37, 3, 2, 0]);
    let before = inv.clone();
    let policy = PlaybackPolicy {
        accuracy: AccuracyPolicy::Preview,
        ..Default::default()
    };
    let mut world = World::new_session(GameBuild::Usa, policy);
    world.install_session_seed(ready.clone());
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    assert!(world.window_send(24, message::START, None));
    let param = WindowParam::EventItemGet {
        item: 11,
        field_06: 1,
    };
    assert!(world.window_send(24, message::SET_PARAMETER, Some(&param)));
    world.prepare_event_item_parameter()?;
    assert!(world.window_send(24, message::OPEN, None));
    let mut tick = 0;
    let mut step = |world: &mut World, button| {
        tick += 1;
        world.messages.windows.set_save_load_pad(button, button);
        world.messages.windows.run(tick, 1.0, None, None);
        world.run_field_window_effects(&mut NoAssets)
    };
    let list = |world: &mut World| {
        world
            .messages
            .windows
            .event_item_window_mut()
            .unwrap()
            .event_item_replacement
            .unwrap()
    };
    for _ in 0..6 {
        step(&mut world, 0)?;
    }
    let confirm = confirm_button();
    let cancel = cancel_button();
    step(&mut world, cancel)?;
    // With all ten key slots occupied even End can only show a warning.
    // Both buttons dismiss it without opening a second confirmation.
    for button in [cancel, confirm, confirm] {
        step(&mut world, confirm)?;
        assert_eq!(list(&mut world).caution(), Some((0.0, false)));
        step(&mut world, button)?;
        let pending = list(&mut world);
        assert_eq!(pending.phase, Phase::Incoming);
        assert!(!pending.can_leave && !pending.exiting);
    }
    for _ in 0..12 {
        step(&mut world, 0)?;
    }
    let window = world.messages.windows.event_item_window_mut().unwrap();
    let remaining = window.event_item_replacement.unwrap();
    assert_eq!(remaining.incoming_len, 1);
    assert_eq!(remaining.incoming[0], (11, 1));
    assert_eq!(window.window_result(), CAMP_RESULT_RUNNING);
    let state = &world.session_seed.as_ref().unwrap().state;
    assert_eq!(state.people.get(1).unwrap().inventory, before);
    Ok(())
}

#[test]
fn event_receipt_resolves_caller_local_and_preserves_quantity() {
    let mut caller = ScriptValues {
        local: [0; 10],
        mode: 2,
    };
    caller.local[0] = 24;
    caller.local[9] = 0x1234_0056;
    for (reference, expected) in [(9900, 24), (9909, 0x56), (856, 856), (9910, 9910)] {
        let mut parameter = WindowParam::EventItemGet {
            item: reference,
            field_06: 3,
        };
        resolve_window_item_parameter(&mut parameter, &caller);
        assert_eq!(
            parameter,
            WindowParam::EventItemGet {
                item: expected,
                field_06: 3
            }
        );
    }
    caller.local[0] = 25;
    let mut parameter = WindowParam::EventItemGet {
        item: 9900,
        field_06: 1,
    };
    resolve_window_item_parameter(&mut parameter, &caller);
    assert_eq!(
        parameter,
        WindowParam::EventItemGet {
            item: 25,
            field_06: 1
        }
    );
}

#[test]
fn field_item_receipt_resolves_only_item_kind_and_retains_full_word() {
    let mut caller = ScriptValues {
        local: [0; 10],
        mode: 2,
    };
    caller.local[0] = 0x1234_0056;
    for (abstraction, reference, expected) in [
        (0, 9900, 0x1234_0056),
        (0, 856, 856),
        (0, 9910, 9910),
        (1, 9900, 9900),
        (2, 9900, 9900),
    ] {
        let mut parameter = WindowParam::ItemGet {
            abstraction,
            item: reference,
        };
        resolve_window_item_parameter(&mut parameter, &caller);
        assert_eq!(
            parameter,
            WindowParam::ItemGet {
                abstraction,
                item: expected
            }
        );
    }
}
