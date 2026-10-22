use lycoris_assets::texture_animation::texture_order_index as select;

#[test]
fn owned_binding_retains_scratch_and_rejects_retired_frames() -> std::io::Result<()> {
    use lycoris_assets::texture_animation::{TextureAnimationStore, frame_dispatch};
    let order = || lycoris_formats::texture_order::TextureOrder {
        mode: 0,
        span: 4,
        textures: vec![96, 128],
        durations: vec![2, 2],
    };
    let mut store = TextureAnimationStore::new(7, 3);
    let first = store.insert(-2, order())?;
    let second = store.insert(5, order())?;
    let mut scratch = None;
    assert!(
        store
            .bind_order(&[first], [1, 2], &mut scratch, |_| Ok(None))
            .is_err()
    );
    assert_eq!(scratch, None);
    let mut visited = Vec::new();
    assert_eq!(
        store.bind_order(&[second, first], [1, 2], &mut scratch, |slot| {
            visited.push(slot);
            Ok(Some([1, 2]))
        })?,
        Some(second)
    );
    assert_eq!(visited, [5]);
    // Scratch survives between controller bindings; a no-write lookup can match.
    assert_eq!(
        store.bind_order(&[first], [1, 2], &mut scratch, |_| Ok(None))?,
        Some(first)
    );
    assert_eq!(
        store.bind_order(&[first, second], [8, 9], &mut scratch, |_| Ok(Some([3, 4])))?,
        None
    );
    assert_eq!(scratch, Some([3, 4]));
    assert_eq!(store.frame(first)?, 0);
    assert_eq!(store.selected_texture(first)?, 96);
    let select_only = frame_dispatch(34, 1, 0, 1, 2.5, 0.)?;
    assert!(select_only.select_controller);
    store.publish_frame(Some(first), select_only)?;
    assert_eq!(store.frame(first)?, 0);
    let write = frame_dispatch(33, 0, 0, 0, 2.5, 0.)?;
    store.publish_frame(Some(first), write)?;
    assert_eq!(store.frame(first)?, 3);
    assert_eq!(store.selected_texture(first)?, 128);
    store.publish_frame(None, write)?;
    let mut other = TextureAnimationStore::new(8, 1);
    let foreign = other.insert(0, order())?;
    assert!(store.publish_frame(Some(foreign), write).is_err());
    store.retire(first)?;
    assert!(store.publish_frame(Some(first), write).is_err());
    assert!(
        store
            .bind_order(&[first], [3, 4], &mut scratch, |_| unreachable!())
            .is_err()
    );
    let replacement = store.insert(-2, order())?;
    assert_ne!(replacement, first);
    assert!(store.insert(7, order()).is_err());
    assert_eq!(store.frame(second)?, 0);
    Ok(())
}

#[test]
fn texture_order_preserves_loop_ping_pong_clamp_and_negative_frame_rules() -> std::io::Result<()> {
    let durations = [2, 3, 1];
    for (frame, index) in [(0, 0), (1, 0), (2, 1), (4, 1), (5, 2), (6, 0), (11, 2)] {
        assert_eq!(select(frame, 6, 0, &durations)?, index);
    }
    assert_eq!(select(6, 6, 1, &durations)?, 2);
    assert_eq!(select(11, 6, 1, &durations)?, 0);
    assert_eq!(select(12, 6, 1, &durations)?, 0);
    assert_eq!(select(6, 6, 2, &durations)?, 2);
    assert_eq!(select(-1, 6, 2, &durations)?, 0);
    assert_eq!(select(-1, 6, 0, &durations)?, 0);
    // Negative exact multiples also decrement the quotient in this function.
    assert_eq!(select(-6, 6, 1, &durations)?, 0);
    // Negative remainder is not normalized before reflection: reaches count.
    assert_eq!(select(-1, 6, 1, &durations)?, 3);
    assert_eq!(select(6, 6, 99, &durations)?, 0);
    assert_eq!(select(0, 6, 0, &[])?, 0);
    assert!(select(0, 0, 0, &durations).is_err());
    Ok(())
}
