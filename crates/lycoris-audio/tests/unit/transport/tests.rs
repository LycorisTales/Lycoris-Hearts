use super::*;

#[test]
fn two_paused_event_skips_can_prime_before_the_next_callback() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = channel(32_768)?;
    let mut generation = control.generation();
    for tick in [2365, 6769] {
        let queued = 32_000;
        tx.try_push(generation, &vec![[1, -1]; queued])?;
        tx.finish(generation)?;
        assert!(tx.available() < 800);
        // No callback between pausing movie output and priming event audio.
        let old = generation;
        generation = tx.try_reprime(&mut control)?.unwrap();
        assert_eq!(tx.available(), 32_768);
        assert_eq!(tx.try_push(old, &[[1, 1]]), Err(Error::StaleGeneration));
        tx.try_push(generation, &[[tick, -tick]; 800])?;
        let mut output = [[0; 2]; 800];
        let report = rx.render(&mut output);
        assert_eq!(report.rendered_frames, 800);
        assert!(!report.completed);
        assert_eq!(output, [[tick, -tick]; 800]);
    }
    Ok(())
}

#[test]
fn paused_reprime_cannot_reclaim_an_active_callbacks_slots() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = channel(1024)?;
    let old = control.generation();
    tx.try_push(old, &[[1, -1]; 1024])?;
    let mut callback = rx.try_render().unwrap();
    let mut chunk = [[0; 2]; 256];
    callback.render(&mut chunk);
    assert_eq!(tx.try_reprime(&mut control)?, None);
    assert_eq!(control.generation(), old);
    assert_eq!(tx.available(), 256);
    callback.render(&mut chunk);
    assert_eq!(chunk, [[1, -1]; 256]);
    drop(callback);
    let new = tx.try_reprime(&mut control)?.unwrap();
    tx.try_push(new, &[[2, -2]; 1024])?;
    assert_eq!(rx.render(&mut chunk).generation, new);
    assert_eq!(chunk, [[2, -2]; 256]);
    Ok(())
}

#[test]
fn paused_reprime_does_not_hide_an_undersized_queue() -> Result<(), Error> {
    let (mut tx, _rx, mut control) = channel(512)?;
    let generation = tx.try_reprime(&mut control)?.unwrap();
    assert_eq!(
        tx.try_push(generation, &[[0, 0]; 800]),
        Err(Error::Full {
            requested: 800,
            available: 512
        })
    );
    Ok(())
}

#[test]
fn cursors_wrap_and_generation_exhaustion_preserves_state() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = channel(4)?;
    tx.0.head.store(usize::MAX - 1, Ordering::Relaxed);
    tx.0.tail.store(usize::MAX - 1, Ordering::Relaxed);
    let frames = [[1, -1], [2, -2], [3, -3], [4, -4]];
    tx.try_push(control.generation(), &frames)?;
    let mut output = [[0; 2]; 4];
    assert_eq!(rx.render(&mut output).rendered_frames, 4);
    assert_eq!(output, frames);
    tx.try_push(control.generation(), &frames)?;
    assert_eq!(rx.render(&mut output).rendered_frames, 4);
    assert_eq!(output, frames);
    control.0.generation.store(u64::MAX, Ordering::Release);
    assert_eq!(control.invalidate(), Err(Error::GenerationExhausted));
    assert_eq!(control.generation(), Generation(u64::MAX));
    Ok(())
}

#[test]
fn stale_cleanup_is_bounded_until_the_new_generation_writes() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = channel(1024)?;
    tx.try_push(control.generation(), &[[1, 1]; 512])?;
    let new = control.invalidate()?;
    let mut output = [[99; 2]; 1];
    let report = rx.render(&mut output);
    assert_eq!((report.discarded_frames, report.rendered_frames), (256, 0));
    tx.try_push(new, &[[2, 2]])?;
    let report = rx.render(&mut output);
    assert_eq!((report.discarded_frames, report.rendered_frames), (256, 1));
    assert_eq!(output, [[2, 2]]);
    Ok(())
}

#[test]
fn end_marker_survives_cursor_wrap_and_future_generation_snapshot() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = channel(4)?;
    tx.0.head.store(usize::MAX - 1, Ordering::Relaxed);
    tx.0.tail.store(usize::MAX - 1, Ordering::Relaxed);
    let old = control.generation();
    let new = control.invalidate()?;
    tx.try_push(new, &[[5, -5]])?;
    tx.finish(new)?;
    let mut output = [[99; 2]; 2];
    let report = rx.render_generation(&mut output, old);
    assert!(!report.completed);
    assert_eq!(report.discarded_frames, 0);
    let report = rx.render(&mut output);
    assert!(report.completed);
    assert_eq!(output, [[5, -5], [0, 0]]);
    assert_eq!(report.completion_silence_frames, 1);
    assert_eq!(rx.0.tail.load(Ordering::Relaxed), 0);
    Ok(())
}
