use super::*;

fn allowed(flags: u8) -> PauseGate {
    PauseGate {
        app_flags_176: Some(0x20),
        app_flags_177: Some(flags),
        movie_active_4c: Some(false),
        app_flags_174: Some(0),
        app_pending_1ac: Some(false),
        background_mode_low6: Some(false),
    }
}

#[test]
fn usa_pause_mask_keeps_independent_causes_and_gated_denials() {
    let timer = ScriptPauseFloat::from_bits(3.0f32.to_bits());
    assert_eq!(timer.pause_mask(allowed(0xcc)), Some(0x1b));

    assert_eq!(timer.pause_mask(allowed(0xce)), Some(0x0a));
    for bit in [4, 8] {
        assert_eq!(
            ScriptPauseFloat::default().pause_mask(allowed(bit)),
            Some(2)
        );
    }
    for gate in [
        PauseGate {
            app_flags_176: Some(0),
            ..allowed(0xc0)
        },
        PauseGate {
            movie_active_4c: Some(true),
            ..allowed(0xc0)
        },
        PauseGate {
            app_flags_174: Some(4),
            ..allowed(0xc0)
        },
        PauseGate {
            app_pending_1ac: Some(true),
            ..allowed(0xc0)
        },
        PauseGate {
            background_mode_low6: Some(true),
            ..allowed(0xc0)
        },
    ] {
        assert_eq!(timer.pause_mask(gate), Some(8));
    }
}

#[test]
fn usa_pause_mask_checks_float_value_and_only_requires_relevant_admission() {
    let partial = PauseGate {
        app_flags_177: Some(0x80),
        ..Default::default()
    };
    for bits in [0, (-0.0f32).to_bits()] {
        assert_eq!(
            ScriptPauseFloat::from_bits(bits).pause_mask(partial),
            Some(8)
        );
    }
    for value in [-1.0f32, 1.0, f32::INFINITY, f32::NAN] {
        let timer = ScriptPauseFloat::from_bits(value.to_bits());
        assert_eq!(timer.pause_mask(allowed(0)), Some(0x10));
        assert_eq!(timer.pause_mask(partial), None);
    }
    assert_eq!(
        ScriptPauseFloat::default().pause_mask(PauseGate {
            app_flags_177: Some(0x40),
            ..Default::default()
        }),
        None
    );
    assert_eq!(
        ScriptPauseFloat::default().pause_mask(PauseGate::default()),
        None
    );
}
