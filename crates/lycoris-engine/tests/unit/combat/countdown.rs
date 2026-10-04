use super::*;

#[test]
fn parameter_and_frame_in_keep_native_flags_and_signed_source_frame() {
    let mut window = CountdownWindow::default();
    assert_eq!(window.status(), 1);
    window.stop(true);
    window.frame_in();
    assert_eq!(window.state(), CountdownState::Create);
    assert!(window.framing());
    assert_eq!(window.status(), 3);
    window.set_parameter();
    assert_eq!(window.state(), CountdownState::Create);
    assert!(!window.framing());
    assert!(window.stopped());
    window.state = CountdownState::Run;
    window.variant = 37;
    window.frame_in();
    window.set_parameter();
    assert_eq!(
        (window.state(), window.variant()),
        (CountdownState::Run, 37)
    );
    assert_eq!(CountdownWindow::frame(5940), 0.0);
    assert_eq!(CountdownWindow::frame(1800), 4140.0);
    assert_eq!(CountdownWindow::frame(0), 5940.0);
    assert_eq!(CountdownWindow::frame(5941), -1.0);
    assert_eq!(CountdownWindow::frame(u32::MAX), 5941.0);
}

#[test]
fn checkpoint_identity_includes_pending_loading_and_all_facade_flags() {
    let mut window = CountdownWindow::default();
    let digest = |window: CountdownWindow| {
        let mut words = Vec::new();
        window.fold_digest(&mut |word| words.push(word));
        words
    };
    let initial = digest(window);
    window.set_parameter();
    assert_ne!(initial, digest(window));
    window.variant = 17;
    window.state = CountdownState::Load;
    window.stop(true);
    window.frame_in();
    let saved = window;
    let baseline = digest(saved);
    window.show(false);
    assert_ne!(baseline, digest(window));
    window = saved;
    assert_eq!(baseline, digest(window));
    window.deleted();
    assert_eq!(
        (window.state(), window.variant(), window.status()),
        (CountdownState::Dormant, 0, 2)
    );
    assert!(window.framing());
}

#[test]
fn frame_truncates_signed_wrapped_words_toward_zero_at_float_boundaries() {
    // The timer normally lies in 0..5940, but native SUBU and CVT.S.W accept
    // the entire word. These are inexact cases where host casts round away
    // from zero; neither a clamp nor a nearest conversion matches the EE.
    for (signed, bits) in [
        (16_777_219i32, 0x4b80_0001),
        (-16_777_219, 0xcb80_0001),
        (i32::MAX, 0x4eff_ffff),
        (-i32::MAX, 0xceff_ffff),
        (i32::MIN, 0xcf00_0000),
    ] {
        let remaining = 5940u32.wrapping_sub(signed as u32);
        assert_eq!(CountdownWindow::frame(remaining).to_bits(), bits);
    }
}
