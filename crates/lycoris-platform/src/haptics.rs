//! A light tap of the phone for each touch-control press
//! (`UIImpactFeedbackGenerator`).
use objc2::{MainThreadMarker, rc::Retained};
use objc2_ui_kit::UIImpactFeedbackGenerator;
use std::cell::RefCell;

thread_local! {
    /// The generator, made on first use (main thread).
    static GENERATOR: RefCell<Option<Retained<UIImpactFeedbackGenerator>>> =
        const { RefCell::new(None) };
}

/// One light impact; does nothing off the main thread.
pub fn tap() {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    GENERATOR.with(|generator| {
        generator
            .borrow_mut()
            .get_or_insert_with(|| UIImpactFeedbackGenerator::new(main))
            .impactOccurredWithIntensity(0.5);
    });
}
