use super::*;

fn image(pixel: [u8; 4], count: usize) -> Vec<u8> {
    pixel.into_iter().cycle().take(count * 4).collect()
}

#[test]
fn first_draw_clears_history_and_only_captures_alpha_below128() {
    let state = PersistenceState::ordinary_main_loop();
    let ordinary = image([200, 100, 50, 128], 576 * 416);
    let result = draw_pixels(&ordinary, None, state, 0x61).unwrap();
    assert!(result.history.unwrap().iter().all(|byte| *byte == 0));
    assert!(
        result
            .scene
            .chunks_exact(4)
            .all(|pixel| pixel == [200, 100, 50, 0])
    );
    let persistent = image([200, 100, 50, 127], 576 * 416);
    let result = draw_pixels(&persistent, None, state, 0x61).unwrap();
    assert!(
        result
            .history
            .unwrap()
            .chunks_exact(4)
            .all(|pixel| pixel == [200, 100, 50, 127])
    );
    assert_eq!(result.scene, persistent);
}

#[test]
fn image_accumulation_adds_source_and_fixed_old_rgb_but_writes_source_alpha() {
    let scene = image([50, 80, 110, 127], 576 * 416);
    let history = image([128, 64, 32, 200], 128 * 256);
    let mut state = PersistenceState::ordinary_main_loop();
    state.capture = false;
    let result = draw_pixels(&scene, Some(&history), state, 0x61).unwrap();
    assert!(
        result
            .history
            .unwrap()
            .chunks_exact(4)
            .all(|pixel| pixel == [73, 91, 115, 127])
    );
    assert_eq!(result.scene, scene);
}

#[test]
fn imported_history_and_future_warm_draw_have_identical_pixels() {
    let state = PersistenceState::ordinary_main_loop();
    let source = image([50, 60, 70, 127], 576 * 416);
    let first = draw_pixels(&source, None, state, 0x61).unwrap();
    let restore = first.history.clone();
    let ordinary = image([20, 40, 60, 128], 576 * 416);
    let warm = draw_pixels(&ordinary, first.history.as_deref(), state, 0x61).unwrap();
    let cold = draw_pixels(&ordinary, restore.as_deref(), state, 0x61).unwrap();
    assert_eq!(warm, cold);
    assert!(
        warm.scene
            .chunks_exact(4)
            .any(|pixel| pixel != [20, 40, 60, 128])
    );
}
