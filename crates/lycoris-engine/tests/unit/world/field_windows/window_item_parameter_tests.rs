use super::resolve_window_item_parameter;
use crate::{event_values::ScriptValues, message::WindowParam};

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
