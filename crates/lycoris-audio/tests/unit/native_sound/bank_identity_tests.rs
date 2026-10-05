use super::*;

// Independent pre-optimization schema: the first component always hashes the
// actual bytes directly; optional vocal metadata is folded in its old order.
fn direct_identity(bytes: &[u8], admission: &NativeSoundBankAdmission) -> [u8; 32] {
    let mut hash = lycoris_core::sha256::Sha256::new();
    hash.update(&lycoris_formats::sac::work::hash(bytes));
    hash.update(&[u8::from(admission.vocal.is_some())]);
    if let Some(vocal) = &admission.vocal {
        hash.update(&vocal.content_sha256);
        hash.update(&(vocal.programs.len() as u32).to_le_bytes());
        for program in vocal.programs.iter() {
            hash.update(&program.to_le_bytes());
        }
    }
    hash.finish()
}

#[test]
fn cached_content_preserves_primary_vocal_and_alternate_identity_schema() {
    let mut admission = bank(-1, 1001, [0x77, 0x25, 0xb3]);
    let voice = bank(-1, 1002, [0x13, 0x57, 0x79]);
    admission.alternate = Some(lycoris_engine::native_sound::NativeVocalBank {
        content_sha256: voice.content_sha256,
        bytes: voice.bytes.clone(),
        programs: Vec::new().into(),
    });
    for programs in [
        None,
        Some(Vec::new()),
        Some(vec![0]),
        Some(vec![7, 2, 65535, 9]),
    ] {
        admission.vocal = programs.map(|programs| lycoris_engine::native_sound::NativeVocalBank {
            content_sha256: voice.content_sha256,
            bytes: voice.bytes.clone(),
            programs: programs.into(),
        });
        for bytes in [
            &admission.bytes,
            &admission.alternate.as_ref().unwrap().bytes,
        ] {
            let expected = direct_identity(bytes, &admission);
            for _ in 0..3 {
                assert_eq!(effective_bank_identity(bytes, &admission), expected);
            }
        }
    }
    let original_identity = effective_bank_identity(&admission.bytes, &admission);
    Arc::make_mut(&mut admission.bytes)[0] ^= 1;
    // A cached content helper never trusts the unchanged claimed SHA.
    assert_ne!(
        effective_bank_identity(&admission.bytes, &admission),
        original_identity
    );
    assert_eq!(
        effective_bank_identity(&admission.bytes, &admission),
        direct_identity(&admission.bytes, &admission)
    );
    assert!(admission.validate().is_err());
}

#[test]
fn reused_arc_run_bindings_match_fresh_bytes_receipts_pcm_and_work_digest() -> io::Result<()> {
    for file_source in [false, true] {
        let mut admission = bank(if file_source { -1 } else { 1 }, 1001, [0x77, 0x25, 0xb3]);
        if file_source {
            let alternate = bank(-1, 1001, [0x13, 0x57, 0x79]);
            admission.alternate = Some(lycoris_engine::native_sound::NativeVocalBank {
                content_sha256: alternate.content_sha256,
                bytes: alternate.bytes,
                programs: Vec::new().into(),
            });
        }
        let initial = driver(true)?;
        let mut reused: Arc<dyn NativeSoundWork> = Arc::new(initial.clone());
        let mut fresh: Arc<dyn NativeSoundWork> = Arc::new(initial);
        let request = play(
            admission.slot,
            if file_source { admission.alias } else { 0 },
        );
        for frame in 1..=8 {
            let reused_admission = admission.clone();
            assert!(Arc::ptr_eq(&admission.bytes, &reused_admission.bytes));
            let mut fresh_admission = admission.clone();
            fresh_admission.bytes = Arc::new(admission.bytes.as_ref().clone());
            if let Some(alternate) = &mut fresh_admission.alternate {
                alternate.bytes = Arc::new(alternate.bytes.as_ref().clone());
            }
            assert!(!Arc::ptr_eq(&admission.bytes, &fresh_admission.bytes));
            reused = reused.bind_bank(&reused_admission)?;
            fresh = fresh.bind_bank(&fresh_admission)?;
            let commands = if frame == 1 {
                vec![(1, NativeSoundCommand::Play { admin: 17, request })]
            } else {
                Vec::new()
            };
            let reused_step = reused.advance(&credit(frame), &commands)?;
            let fresh_step = fresh.advance(&credit(frame), &commands)?;
            assert_eq!(reused_step.receipts, fresh_step.receipts);
            if frame == 1 {
                assert_eq!(
                    reused_step.receipts,
                    [(
                        1,
                        NativeSoundReceipt::Play {
                            admin: 17,
                            handle: Some(16)
                        }
                    )]
                );
            }
            assert_eq!(reused_step.output, fresh_step.output);
            assert_eq!(
                digest(reused_step.next.as_ref()),
                digest(fresh_step.next.as_ref())
            );
            reused = reused_step.next;
            fresh = fresh_step.next;
        }
    }
    Ok(())
}

#[test]
fn public_driver_refuses_changed_claims_and_new_mutated_admissions_after_warmup() -> io::Result<()>
{
    let original = bank(1, 1001, [0x77, 0x25, 0xb3]);
    let work = driver(false)?.bind_bank(&original)?;
    let before = digest(work.as_ref());
    let mut changed = original.clone();
    changed.content_sha256[0] ^= 1;
    assert!(work.bind_bank(&changed).is_err());
    changed = original.clone();
    Arc::make_mut(&mut changed.bytes)[0] ^= 1;
    assert!(work.bind_bank(&changed).is_err());
    assert_eq!(digest(work.as_ref()), before);
    assert_eq!(digest(work.bind_bank(&original)?.as_ref()), before);
    Ok(())
}
