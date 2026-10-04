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
fn each_layer_observes_alpha_written_by_preceding_layer() {
    let scene = image([10, 20, 30, 128], 576 * 416);
    let history = image([100, 80, 60, 128], 128 * 256);
    let mut state = PersistenceState::ordinary_main_loop();
    state.image = false;
    state.capture = false;
    state.layer_count = 2;
    let result = draw_pixels(&scene, Some(&history), state, 0x61).unwrap();
    // The first alpha85 succeeds; it writes85, so the next DATE test fails.
    assert!(
        result
            .scene
            .chunks_exact(4)
            .all(|pixel| pixel == [69, 59, 49, 85])
    );
    assert_eq!(result.history.as_deref(), Some(history.as_slice()));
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
fn disabled_draw_preserves_uninitialized_history_and_exact_pixel_inputs() {
    let scene = image([1, 2, 3, 129], 576 * 416);
    let state = PersistenceState::default();
    let result = draw_pixels(&scene, None, state, 0x61).unwrap();
    assert_eq!(result.scene, scene);
    assert_eq!(result.history, None);
    assert!(draw_pixels(&scene[..scene.len() - 1], None, state, 0x61).is_err());
    assert!(draw_pixels(&scene, Some(&[0; 4]), state, 0x61).is_err());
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
