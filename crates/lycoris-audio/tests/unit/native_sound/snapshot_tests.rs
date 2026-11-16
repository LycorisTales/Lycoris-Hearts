use super::*;

/// A dual-lane driver with live SE and dialogue voices, a room change in its
/// effect DMA, a deferred Play and an unselected map bank: every kind of state
/// a session snapshot must carry.
fn busy_driver() -> io::Result<Arc<dyn NativeSoundWork>> {
    let mut voice = bank(-1, 1001, [0x13, 0x57, 0x79]);
    voice.alternates[0] = Some(lycoris_engine::native_sound::NativeVocalBank {
        content_sha256: voice.content_sha256,
        bytes: voice.bytes.clone(),
        programs: Arc::from([]),
    });
    let initial = driver(true)?
        .bind_bank(&bank(0, 0, [0x77, 0x25, 0xb3]))?
        .bind_bank(&voice)?;
    let room = initial.profile().rooms[3];
    let start = initial.advance(
        &credit(1),
        &[
            (
                1,
                NativeSoundCommand::Play {
                    admin: 10,
                    request: play(0, 0),
                },
            ),
            (
                2,
                NativeSoundCommand::Play {
                    admin: 11,
                    request: play(-1, 1001),
                },
            ),
            (
                3,
                NativeSoundCommand::Play {
                    admin: 12,
                    request: play(-2, 2002),
                },
            ),
            (
                4,
                NativeSoundCommand::SetReverb {
                    request: 13,
                    parameters: room,
                },
            ),
        ],
    )?;
    start.next.bind_bank(&bank(8, 241, [0x31, 0x42, 0x53]))
}

fn saved_and_loaded(
    work: &Arc<dyn NativeSoundWork>,
) -> io::Result<(Vec<u8>, Arc<dyn NativeSoundWork>)> {
    let bytes = work.snapshot()?;
    let loaded = driver(true)?.restore_snapshot(&bytes)?;
    Ok((bytes, loaded))
}

#[test]
fn snapshot_round_trip_keeps_digest_and_every_later_step() -> io::Result<()> {
    let mut work = busy_driver()?;
    for frame in 2..=8 {
        let (bytes, loaded) = saved_and_loaded(&work)?;
        assert_eq!(digest(loaded.as_ref()), digest(work.as_ref()));
        assert_eq!(loaded.iop_frame(), work.iop_frame());
        assert_eq!(loaded.pending_bank_demands(), work.pending_bank_demands());
        loaded.validate()?;
        // Saving the loaded driver writes the same state again.
        assert_eq!(loaded.snapshot()?, bytes);
        // The loaded driver runs on exactly as the uninterrupted one.
        let mut original = Arc::clone(&work);
        let mut restored = loaded;
        for ahead in 0..3 {
            let next = original.advance(&credit(frame + ahead), &[])?;
            let again = restored.advance(&credit(frame + ahead), &[])?;
            same_step(&next, &again);
            original = next.next;
            restored = again.next;
        }
        work = work.advance(&credit(frame), &[])?.next;
    }
    Ok(())
}

#[test]
fn snapshot_refuses_a_cold_driver_of_another_profile() -> io::Result<()> {
    let work = busy_driver()?;
    let bytes = work.snapshot()?;
    let mut other = driver(true)?;
    other.profile.rooms[0].depth = 0;
    assert!(other.restore_snapshot(&bytes).is_err());
    assert!(
        driver(true)?
            .restore_snapshot(&bytes[..bytes.len() / 2])
            .is_err()
    );
    Ok(())
}
