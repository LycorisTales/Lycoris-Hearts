use super::*;

#[test]
fn provider_is_created_on_worker_without_send_requirement() -> Result<(), InputError> {
    let caller = std::thread::current().id();
    let (owners, owner) = mpsc::sync_channel(1);
    let discovery = Discovery::spawn(
        move || {
            owners
                .send(std::thread::current().id())
                .map_err(|error| InputError(error.to_string()))?;
            // Rc is intentionally !Send, just like a native interface whose
            // ownership must remain on the thread where it was constructed.
            Ok(std::rc::Rc::new(17u32))
        },
        |provider| Ok(vec![**provider]),
    )?;
    assert_ne!(
        owner
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| InputError(error.to_string()))?,
        caller
    );
    let answer = discovery
        .result
        .recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| InputError(error.to_string()))??;
    assert_eq!(answer, vec![17]);
    Ok(())
}

#[test]
fn refresh_never_waits_for_busy_worker_and_coalesces_requests() -> Result<(), InputError> {
    let (request, requests) = mpsc::sync_channel(1);
    let (results, result) = mpsc::sync_channel(1);
    let mut discovery = Discovery::<u32> {
        request,
        result,
        pending: false,
    };
    assert_eq!(discovery.refresh()?, None);
    assert_eq!(requests.try_recv(), Ok(()));
    // An unfinished worker has no result. Further refreshes must return
    // immediately and must not enqueue more native enumeration work.
    for _ in 0..100 {
        assert_eq!(discovery.refresh()?, None);
    }
    assert_eq!(requests.try_recv(), Err(TryRecvError::Empty));
    results
        .try_send(Ok(vec![7]))
        .map_err(|error| InputError(error.to_string()))?;
    assert_eq!(discovery.refresh()?, Some(vec![7]));
    assert_eq!(requests.try_recv(), Ok(()));
    Ok(())
}
