use super::*;

/// Loading this sound bank changes nothing on `work`: the check says so, and a full bind
/// keeps every folded and saved bit and the next step.
fn assert_unchanged(
    work: &Arc<dyn NativeSoundWork>,
    admission: &NativeSoundBankAdmission,
) -> io::Result<()> {
    assert!(work.binds_unchanged(admission));
    let bound = work.bind_bank(admission)?;
    assert_eq!(digest(bound.as_ref()), digest(work.as_ref()));
    // The saved bytes also cover the state the digest leaves out.
    assert!(bound.snapshot()? == work.snapshot()?);
    let next = credit(work.iop_frame() + 1);
    same_step(&bound.advance(&next, &[])?, &work.advance(&next, &[])?);
    Ok(())
}

fn ask(serial: u64, request: NativeSePlay) -> (u64, NativeSoundCommand) {
    (
        serial,
        NativeSoundCommand::Play {
            admin: 100 + serial,
            request,
        },
    )
}

#[test]
fn unchanged_rebind_matches_a_full_bind_and_its_next_step() -> io::Result<()> {
    // A resident bank, before and after a Play makes it sound.
    let resident = bank(1, 0, [0x77, 0x25, 0xb3]);
    let bound = driver(true)?.bind_bank(&resident)?;
    assert_unchanged(&bound, &resident)?;
    let sounding = bound.advance(&credit(1), &[ask(1, play(1, 0))])?;
    assert_eq!(sounding.output.sounding_se, 1);
    assert_unchanged(&sounding.next, &resident)?;

    // A file bank still awaiting its Play; the recording lane has no line of
    // its own and keeps silent.
    let file = bank(-1, 1001, [0x13, 0x57, 0x79]);
    let pending = driver(true)?.bind_bank(&file)?;
    assert_unchanged(&pending, &file)?;

    // A map bank its ReadyData load has selected.
    let map = bank(8, 241, [0x31, 0x42, 0x53]);
    let loaded = driver(true)?
        .bind_bank(&map)?
        .advance(&credit(1), &[(1, load_bank(1, &map))])?;
    assert!(loaded.next.bank_prepared(play(8, 0)));
    assert_unchanged(&loaded.next, &map)?;

    // An absent file source after its first mark.
    let absent = NativeSoundBankAdmission::absent(-1, 3, 0);
    let asked = [ask(1, play(-1, 0))];
    let waiting = driver(true)?.advance(&credit(1), &asked)?;
    let marked = waiting.next.bind_bank(&absent)?;
    assert_unchanged(&marked, &absent)?;
    Ok(())
}

#[test]
fn rebind_that_changes_the_driver_is_not_unchanged() -> io::Result<()> {
    // A replaced resident bank: the first re-bind loads the new body and only
    // the next one collects the old bank. The collectable clause is
    // required for exactness; never drop it to make this pass.
    let first = bank(1, 0, [0x77, 0x25, 0xb3]);
    let second = bank(1, 0, [0x13, 0x57, 0x79]);
    let old = driver(false)?.bind_bank(&first)?;
    let replaced = old.bind_bank(&second)?;
    assert_ne!(digest(replaced.as_ref()), digest(old.as_ref()));
    assert!(!replaced.binds_unchanged(&second));
    let collected = replaced.bind_bank(&second)?;
    assert_ne!(digest(collected.as_ref()), digest(replaced.as_ref()));
    assert!(collected.binds_unchanged(&second));

    // A file bank whose Play attempt has cleared its reservation.
    let file = bank(-1, 1001, [0x13, 0x57, 0x79]);
    let attempted = driver(false)?
        .bind_bank(&file)?
        .advance(&credit(1), &[ask(1, play(-1, 1001))])?;
    assert!(!attempted.next.binds_unchanged(&file));
    let rebound = attempted.next.bind_bank(&file)?;
    assert_ne!(digest(rebound.as_ref()), digest(attempted.next.as_ref()));

    // A bank never bound, a map bank still awaiting its load, and an absent
    // source not yet marked.
    let fresh = driver(false)?;
    assert!(!fresh.binds_unchanged(&first));
    let map = bank(8, 241, [0x31, 0x42, 0x53]);
    assert!(!fresh.bind_bank(&map)?.binds_unchanged(&map));
    assert!(!fresh.binds_unchanged(&NativeSoundBankAdmission::absent(-1, 3, 0)));
    Ok(())
}

#[test]
fn recording_lane_index_is_the_array_position() -> io::Result<()> {
    // Lane 0 unarmed and lane 1 armed: lane 1 reads `alternates[1]`.
    let mut lanes = driver(false)?;
    lanes.secondary[1] = Some(SoundLane::new(crate::reverb::tests::profile())?);
    let plain = bank(-1, 1001, [0x77, 0x25, 0xb3]);
    let spoken = bank(-1, 1001, [0x13, 0x57, 0x79]);
    let mut dubbed = plain.clone();
    dubbed.alternates[1] = Some(lycoris_engine::native_sound::NativeVocalBank {
        content_sha256: spoken.content_sha256,
        bytes: spoken.bytes,
        programs: Vec::new().into(),
    });
    // Lane 1 has no line of its own for `plain` and keeps silent.
    let work = lanes.bind_bank(&plain)?;
    assert!(work.binds_unchanged(&plain));
    // Its own line is still to bind there.
    assert!(!work.binds_unchanged(&dubbed));
    let dubbed_work = work.bind_bank(&dubbed)?;
    assert_ne!(digest(dubbed_work.as_ref()), digest(work.as_ref()));
    Ok(())
}
