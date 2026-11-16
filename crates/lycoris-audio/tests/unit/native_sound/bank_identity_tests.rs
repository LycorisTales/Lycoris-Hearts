use super::*;

#[test]
fn reused_arc_run_bindings_match_fresh_bytes_receipts_pcm_and_work_digest() -> io::Result<()> {
    for file_source in [false, true] {
        let mut admission = bank(if file_source { -1 } else { 1 }, 1001, [0x77, 0x25, 0xb3]);
        if file_source {
            let alternate = bank(-1, 1001, [0x13, 0x57, 0x79]);
            admission.alternates[0] = Some(lycoris_engine::native_sound::NativeVocalBank {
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
            if let Some(alternate) = &mut fresh_admission.alternates[0] {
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
