use super::*;

#[test]
fn cancellation_drops_and_joins_worker_waiting_on_full_queue() -> io::Result<()> {
    let (mut producer, _consumer, control) = transport::channel(1).map_err(transport_error)?;
    let generation = control.generation();
    producer
        .try_push(generation, &[[1, -1]])
        .map_err(transport_error)?;
    let progress = Arc::new(Progress::default());
    let observed = Arc::clone(&progress);
    let thread_progress = Arc::clone(&progress);
    let handle = thread::spawn(move || {
        let result = enqueue(&thread_progress, || producer.finish(generation));
        thread_progress.done.store(true, Ordering::Release);
        result
    });
    let worker = Worker {
        progress,
        handle: Some(handle),
        failure: None,
    };
    drop(worker);
    assert!(observed.done.load(Ordering::Acquire));
    assert!(observed.cancelled.load(Ordering::Acquire));
    Ok(())
}
