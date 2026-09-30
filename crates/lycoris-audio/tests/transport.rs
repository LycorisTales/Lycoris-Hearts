use lycoris_audio::transport::{self, Error};

#[test]
fn full_finish_retry_and_partial_tail_complete_without_underrun() -> Result<(), Error> {
    let (mut tx, mut rx, control) = transport::channel(2)?;
    let generation = control.generation();
    tx.try_push(generation, &[[1, -1], [2, -2]])?;
    assert_eq!(
        tx.finish(generation),
        Err(Error::Full {
            requested: 1,
            available: 0
        })
    );
    let mut first = [[0; 2]; 1];
    assert_eq!(rx.render(&mut first).rendered_frames, 1);
    assert_eq!(first, [[1, -1]]);
    tx.finish(generation)?;
    assert_eq!(tx.try_push(generation, &[[3, -3]]), Err(Error::Finished));
    assert_eq!(tx.try_push(generation, &[]), Err(Error::Finished));
    assert_eq!(tx.finish(generation), Err(Error::Finished));
    let mut tail = [[99; 2]; 3];
    let report = rx.render(&mut tail);
    assert_eq!(tail, [[2, -2], [0, 0], [0, 0]]);
    assert!(report.completed);
    assert_eq!(
        (
            report.rendered_frames,
            report.missing_frames,
            report.completion_silence_frames
        ),
        (1, 0, 2)
    );
    let report = rx.render(&mut tail);
    assert_eq!(tail, [[0; 2]; 3]);
    assert_eq!(
        (
            report.rendered_frames,
            report.missing_frames,
            report.completion_silence_frames
        ),
        (0, 0, 3)
    );
    assert!(report.completed);
    Ok(())
}

#[test]
fn stale_end_marker_does_not_finish_new_generation_and_restart_works() -> Result<(), Error> {
    let (mut tx, mut rx, mut control) = transport::channel(4)?;
    let old = control.generation();
    tx.try_push(old, &[[1, -1]])?;
    tx.finish(old)?;
    let new = control.invalidate()?;
    tx.try_push(new, &[[2, -2]])?;
    let mut output = [[99; 2]; 2];
    let report = rx.render(&mut output);
    assert_eq!(output, [[2, -2], [0, 0]]);
    assert!(!report.completed);
    assert_eq!(
        (
            report.discarded_frames,
            report.missing_frames,
            report.completion_silence_frames
        ),
        (1, 1, 0)
    );
    tx.finish(new)?;
    assert!(rx.render(&mut output).completed);
    let next = control.invalidate()?;
    tx.try_push(next, &[[3, -3]])?;
    let report = rx.render(&mut output);
    assert!(!report.completed);
    assert_eq!(output, [[3, -3], [0, 0]]);
    assert_eq!(report.missing_frames, 1);
    Ok(())
}

#[test]
fn exact_buffer_boundary_defers_marker_and_empty_render_preserves_it() -> Result<(), Error> {
    let (mut tx, mut rx, control) = transport::channel(2)?;
    let generation = control.generation();
    tx.try_push(generation, &[[4, -4]])?;
    tx.finish(generation)?;
    let mut output = [[0; 2]; 1];
    let report = rx.render(&mut output);
    assert!(!report.completed);
    assert_eq!(report.missing_frames, 0);
    assert!(!rx.render(&mut []).completed);
    let report = rx.render(&mut output);
    assert!(report.completed);
    assert_eq!(report.completion_silence_frames, 1);
    assert_eq!(report.missing_frames, 0);
    Ok(())
}

#[test]
fn full_queue_preserves_pcm_and_wraps_in_order() {
    let (mut tx, mut rx, control) = transport::channel(4).unwrap_or_else(|e| panic!("{e:?}"));
    let generation = control.generation();
    let frames = [[i16::MIN, i16::MAX], [1, -1], [2, -2], [3, -3]];
    tx.try_push(generation, &frames)
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        tx.try_push(generation, &[[99, 99]]),
        Err(Error::Full {
            requested: 1,
            available: 0
        })
    );
    let mut first = [[0; 2]; 3];
    assert_eq!(rx.render(&mut first).missing_frames, 0);
    assert_eq!(&first, &frames[..3]);
    tx.try_push(generation, &[[4, -4], [5, -5]])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut last = [[99; 2]; 4];
    let report = rx.render(&mut last);
    assert_eq!(last, [[3, -3], [4, -4], [5, -5], [0, 0]]);
    assert_eq!((report.rendered_frames, report.missing_frames), (3, 1));
}

#[test]
fn invalidation_discards_old_session_without_playing_or_reordering_it() {
    let (mut tx, mut rx, mut control) = transport::channel(4).unwrap_or_else(|e| panic!("{e:?}"));
    let old = control.generation();
    tx.try_push(old, &[[10, 10], [20, 20]])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let new = control.invalidate().unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(tx.try_push(old, &[[30, 30]]), Err(Error::StaleGeneration));
    tx.try_push(new, &[[40, -40]])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut output = [[99; 2]; 2];
    let report = rx.render(&mut output);
    assert_eq!(output, [[40, -40], [0, 0]]);
    assert_eq!(report.generation, new);
    assert_eq!(
        (
            report.discarded_frames,
            report.rendered_frames,
            report.missing_frames
        ),
        (2, 1, 1)
    );
}

#[test]
fn independent_threads_preserve_every_sample_under_backpressure() {
    let (mut tx, mut rx, control) = transport::channel(64).unwrap_or_else(|e| panic!("{e:?}"));
    let generation = control.generation();
    let producer = std::thread::spawn(move || {
        for value in 0..20_000i16 {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                match tx.try_push(generation, &[[value, -value]]) {
                    Ok(()) => break,
                    Err(Error::Full { .. }) => {
                        assert!(std::time::Instant::now() < until, "consumer stalled");
                        std::thread::yield_now();
                    }
                    result => panic!("unexpected {result:?}"),
                }
            }
        }
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut next = 0i16;
    let mut output = [[0; 2]; 17];
    while next < 20_000 {
        assert!(std::time::Instant::now() < until, "producer stalled");
        let report = rx.render(&mut output);
        for &frame in &output[..report.rendered_frames] {
            assert_eq!(frame, [next, -next]);
            next += 1;
        }
        std::thread::yield_now();
    }
    producer
        .join()
        .unwrap_or_else(|_| panic!("producer panicked"));
}

#[test]
fn invalid_capacities_are_rejected_before_allocation() {
    for capacity in [0, 3, (1 << 20) + 1, usize::MAX] {
        assert!(matches!(
            transport::channel(capacity),
            Err(Error::InvalidCapacity)
        ));
    }
}
