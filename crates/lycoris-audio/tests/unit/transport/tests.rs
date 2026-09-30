use super::*;

#[test]
fn newer_generation_after_snapshot_is_preserved() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = channel(4)?;
    let snapshot = control.generation();
    let new = control.invalidate()?;
    tx.try_push(new, &[[7, -7]])?;
    let mut output = [[99; 2]; 1];
    let report = rx.render_generation(&mut output, snapshot);
    assert_eq!((report.discarded_frames, report.rendered_frames), (0, 0));
    assert_eq!(output, [[0, 0]]);
    assert_eq!(rx.render(&mut output).rendered_frames, 1);
    assert_eq!(output, [[7, -7]]);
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
fn stale_cleanup_is_bounded_even_for_large_queue() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = channel(1024)?;
    tx.try_push(control.generation(), &[[1, 1]; 512])?;
    let new = control.invalidate()?;
    tx.try_push(new, &[[2, 2]])?;
    let mut output = [[99; 2]; 1];
    assert_eq!(rx.render(&mut []).discarded_frames, 0);
    assert_eq!(rx.render(&mut output).discarded_frames, 256);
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

#[test]
fn stale_end_markers_count_toward_cleanup_budget() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = channel(512)?;
    for _ in 0..300 {
        tx.finish(control.generation())?;
        control.invalidate()?;
    }
    tx.try_push(control.generation(), &[[6, -6]])?;
    let mut output = [[99; 2]; 1];
    let report = rx.render(&mut output);
    assert!(!report.completed);
    assert_eq!(report.rendered_frames, 0);
    assert_eq!(
        rx.0.tail.load(Ordering::Relaxed),
        MAX_STALE_FRAMES_PER_RENDER
    );
    assert_eq!(rx.render(&mut output).rendered_frames, 1);
    assert_eq!(output, [[6, -6]]);
    Ok(())
}
