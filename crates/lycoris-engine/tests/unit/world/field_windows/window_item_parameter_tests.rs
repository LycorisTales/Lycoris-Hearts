use super::{resolve_window_character_parameter, resolve_window_item_parameter};
use crate::{defaults::ScriptDefaults, event_values::ScriptValues, message::WindowParam};

/// Caller defaults (285, 3); local 0 packs character 0x60, variant 2; the
/// common owner maps 9900 to 41.
fn resolve_for_caller(parameter: &mut WindowParam) {
    let defaults = ScriptDefaults {
        status: 0,
        character: 285,
        variant: 3,
        object_name: [0; 16],
    };
    let mut caller = ScriptValues {
        local: [0; 10],
        mode: 2,
    };
    caller.local[0] = 0x0002_0060;
    resolve_window_character_parameter(
        parameter,
        &defaults,
        &caller,
        |code| Ok(if code == 9900 { 41 } else { code }),
        |code| Ok((code, 0)),
    );
}

#[test]
fn friend_get_card_resolves_caller_character_before_set_parameter() {
    for (reference, expected) in [(0, 285), (9953, 0x60), (9900, 41), (96, 96)] {
        let mut parameter = WindowParam::FriendGet {
            character: reference,
        };
        resolve_for_caller(&mut parameter);
        assert_eq!(
            parameter,
            WindowParam::FriendGet {
                character: expected
            }
        );
    }
}

#[test]
fn chr_in_out_resolves_caller_character_and_keeps_flags() {
    let flags = [true, false, true];
    for (reference, expected) in [(0, 285), (9953, 0x60), (9900, 41), (96, 96)] {
        let mut parameter = WindowParam::EventChrInOut {
            character: reference,
            flags,
        };
        resolve_for_caller(&mut parameter);
        assert_eq!(
            parameter,
            WindowParam::EventChrInOut {
                character: expected,
                flags
            }
        );
    }
}

#[test]
fn battle_analysis_keeps_the_resolved_variant() {
    for (reference, expected) in [
        (0, (285, 3)),
        (9953, (0x60, 2)),
        (9900, (41, 0)),
        (96, (96, 0)),
    ] {
        let mut parameter = WindowParam::BattleAnalysis {
            character: reference,
            variant: 0,
        };
        resolve_for_caller(&mut parameter);
        assert_eq!(
            parameter,
            WindowParam::BattleAnalysis {
                character: expected.0,
                variant: expected.1
            }
        );
    }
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
