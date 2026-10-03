use super::*;

struct NullMapArchive {
    disk: lycoris_core::DiskIndex,
    bytes: Vec<u8>,
}
impl lycoris_formats::source::AssetSource for NullMapArchive {
    fn indices(&self) -> Vec<lycoris_core::DiskIndex> {
        vec![self.disk]
    }
    fn size(&self, disk: lycoris_core::DiskIndex) -> io::Result<u64> {
        if disk == self.disk {
            Ok(self.bytes.len() as u64)
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    }
    fn read_range(
        &self,
        disk: lycoris_core::DiskIndex,
        offset: u64,
        length: u64,
    ) -> io::Result<Vec<u8>> {
        if disk != self.disk {
            return Err(io::ErrorKind::NotFound.into());
        }
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start
            .checked_add(usize::try_from(length).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("fixture read overflow"))?;
        self.bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or(io::ErrorKind::UnexpectedEof.into())
    }
}

fn bundle(map: u32) -> PreparedMapBundle {
    // A complete map bundle needs proof of native attachment5 absence. A
    // missing archive is not that proof, even for passive service fixtures.
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&10u32.to_le_bytes());
    for _ in 0..10 {
        bytes.extend_from_slice(&u32::MAX.to_le_bytes());
    }
    let source = NullMapArchive {
        disk: lycoris_core::DiskIndex(map + 206),
        bytes,
    };
    let archive =
        lycoris_assets::map_archive::PreparedMapArchive::load_in_session(&source, map, 1024)
            .unwrap()
            .unwrap();
    assert_eq!(archive.attachments()[4], None);
    let (bundle, report) = PreparedMapBundle::prepare(map, Some(&archive), &mut || false).unwrap();
    assert!(report.notes.is_empty());
    bundle.validate(&report).unwrap();
    bundle
}
fn service(budget: usize) -> Arc<Service> {
    let service = Service::new(Config {
        budget,
        delay: Duration::ZERO,
    });
    service.bind_source(source_key("fixture")).unwrap();
    service
}
fn complete(service: &Service, map: u32) {
    let job = service.take(true).unwrap();
    assert_eq!(job.map(), map);
    service.finish(job, Ok(bundle(map)));
}

#[test]
fn shared_demand_promotes_once_and_survives_one_subscriber_cancelling() {
    let service = service(100_000);
    let a = service.client("fixture");
    let b = service.client("fixture");
    a.request(1, Priority::Adjacent).unwrap();
    b.request(1, Priority::Native).unwrap();
    a.reconcile(&[]).unwrap();
    let job = service.take(false).unwrap();
    assert_eq!(job.priority, Priority::Native);
    assert!(
        service.take(true).is_none(),
        "one worker reservation at a time"
    );
    service.finish(job, Ok(bundle(1)));
    assert!(matches!(
        b.request(1, Priority::Native).unwrap(),
        Answer::Ready(_)
    ));
    assert_eq!(service.stats().started, 1);
    assert_eq!(service.stats().promotions, 1);
    assert!(service.stats().pinned > 0);
}

#[test]
fn cancelled_epoch_cannot_complete_a_replacement_request_for_the_same_map() {
    let service = service(100_000);
    let old = service.client("fixture");
    old.request(1, Priority::Native).unwrap();
    let old_job = service.take(false).unwrap();
    drop(old);
    let new = service.client("fixture");
    new.request(1, Priority::Native).unwrap();
    assert!(old_job.cancelled());
    assert_eq!(
        service.stats().scratch_reserved,
        SCRATCH_RESERVATION,
        "cancellation does not release a decoder that still runs"
    );
    service.finish(old_job, Ok(bundle(1)));
    assert!(matches!(
        new.request(1, Priority::Native).unwrap(),
        Answer::Pending
    ));
    complete(&service, 1);
    assert_eq!(service.stats().stale, 1);
    assert_eq!(service.stats().scratch_reserved, 0);
}

#[test]
fn seeding_an_entry_cancels_duplicate_work_but_preserves_other_owners() {
    let service = service(100_000);
    let a = service.client("fixture");
    let b = service.client("fixture");
    b.request(1, Priority::Native).unwrap();
    let job = service.take(false).unwrap();
    a.seed(bundle(1)).unwrap();
    drop(a);
    assert!(job.cancelled());
    service.finish(job, Ok(bundle(1)));
    assert!(matches!(
        b.request(1, Priority::Native).unwrap(),
        Answer::Ready(_)
    ));
    assert!(service.stats().pinned > 0);
    assert_eq!(service.stats().started, 1);
}

#[test]
fn speculation_queue_and_cache_are_bounded_and_native_work_wins() {
    let charge = bundle(1).retained_bytes();
    let service = service(charge * 2);
    let client = service.client("fixture");
    for map in 1..=MAX_QUEUE as u32 {
        client.request(map, Priority::Adjacent).unwrap();
    }
    assert!(matches!(
        client.request(90, Priority::Adjacent).unwrap(),
        Answer::Deferred
    ));
    client.request(90, Priority::Native).unwrap();
    assert!(service.stats().queued <= MAX_QUEUE);
    complete(&service, 90);
    for map in 100..150 {
        client
            .reconcile(&[(90, Priority::Native), (map, Priority::Adjacent)])
            .unwrap();
        complete(&service, map);
        let stats = service.stats();
        assert!(stats.retained - stats.pinned <= charge * 2);
        assert!(matches!(
            client.request(90, Priority::Native).unwrap(),
            Answer::Ready(_)
        ));
    }
    assert!(service.stats().evictions >= 48);
    assert_eq!(service.stats().started, 51);
}

#[test]
fn oversized_speculation_defers_without_retry_and_still_loads_on_demand() {
    let service = service(1);
    let client = service.client("fixture");
    client.request(1, Priority::Adjacent).unwrap();
    complete(&service, 1);
    for _ in 0..50 {
        assert!(matches!(
            client.request(1, Priority::Adjacent).unwrap(),
            Answer::Deferred
        ));
    }
    assert!(service.take(true).is_none());
    assert_eq!(service.stats().started, 1);
    client.request(1, Priority::Native).unwrap();
    complete(&service, 1);
    assert!(matches!(
        client.request(1, Priority::Native).unwrap(),
        Answer::Ready(_)
    ));
    assert_eq!(service.stats().retained, service.stats().pinned);
    drop(client);
    assert_eq!(service.stats().retained, 0);
}

#[test]
fn partial_wrong_source_and_wrong_map_results_never_publish() {
    let service = service(100_000);
    let client = service.client("fixture");
    assert!(
        service
            .client("other source")
            .request(1, Priority::Native)
            .is_err()
    );
    let mut partial = PreparedMapBundle::default();
    partial.map = 1;
    assert!(client.seed(partial).is_err());
    client.request(1, Priority::Native).unwrap();
    let job = service.take(false).unwrap();
    service.finish(job, Ok(bundle(2)));
    assert!(matches!(
        client.request(1, Priority::Native).unwrap(),
        Answer::Unavailable(_)
    ));
    assert_eq!(service.stats().retained, 0);
}

#[test]
fn missing_archive_cannot_seed_native_ground_absence_as_a_complete_bundle() {
    let (bundle, report) = PreparedMapBundle::prepare(1, None, &mut || false).unwrap();
    let error = bundle.validate(&report).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("native ground metadata"));
    let service = service(100_000);
    let client = service.client("fixture");
    assert!(client.seed(bundle).is_err());
    assert_eq!(service.stats().retained, 0);
    assert_eq!(service.stats().pinned, 0);
}

#[test]
fn shutdown_wakes_a_blocked_consumer_with_the_worker_failure() {
    let service = service(100_000);
    let client = service.client("fixture");
    let (send, receive) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        send.send(client.wait(1).err().unwrap().to_string())
            .unwrap();
    });
    service.close("fixture worker failure");
    assert_eq!(
        receive.recv_timeout(Duration::from_secs(1)).unwrap(),
        "fixture worker failure"
    );
    thread.join().unwrap();
}

#[test]
fn delayed_transport_prepares_now_and_holds_only_completion() {
    let service = Service::new(Config {
        budget: 100_000,
        delay: Duration::from_millis(40),
    });
    service.bind_source(source_key("fixture")).unwrap();
    let client = service.client("fixture");
    client.request(1, Priority::Confirmed).unwrap();
    complete(&service, 1);
    assert_eq!(service.stats().started, 1);
    assert!(matches!(
        client.request(1, Priority::Native).unwrap(),
        Answer::Pending
    ));
    assert!(client.wait(1).is_ok());
    client.request(1, Priority::Confirmed).unwrap();
    assert_eq!(
        service.stats().pinned,
        service.stats().retained,
        "a hint cannot demote native ownership"
    );
}
