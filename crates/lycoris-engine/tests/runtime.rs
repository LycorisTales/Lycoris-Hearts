use lycoris_engine::{
    flags::EventFlags,
    runtime::ScriptRuntime,
    script::{Cursor, StepEnd},
};
use lycoris_formats::evd::Script;

#[test]
fn background_owner_runs_in_command_order_and_allocation_failure_does_not_yield()
-> std::io::Result<()> {
    use lycoris_engine::background::{BackgroundSlot, BackgroundSlots, LoadStart};
    let data: Vec<_> = [0x01445645u32, 0, 0, 0x80000140, 303, 0x00000110, 0x00010007]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for allocation_fails in [false, true] {
        let mut slots = BackgroundSlots::from_slots(std::array::from_fn(|_| BackgroundSlot {
            map: 0,
            status: 0,
            flags: 0,
            resource: None::<u32>,
        }));
        let mut runtime = ScriptRuntime::new(
            Script::parse(&data, 1024, 0)?,
            EventFlags::from_words([0; 256]),
            Cursor(Some(12)),
        );
        let mut calls = 0;
        let report = runtime.step_with_background(
            10,
            1.,
            false,
            || false,
            |request| {
                calls += 1;
                slots.load_ordinary(
                    request,
                    |map| {
                        assert_eq!(map, 303);
                        Ok(Some(509))
                    },
                    |_, slot| {
                        assert_eq!(slot.status, 0);
                        Ok(())
                    },
                    |file| {
                        Ok(if allocation_fails {
                            LoadStart::AllocationFailed
                        } else {
                            LoadStart::Started(file)
                        })
                    },
                )
            },
        )?;
        assert_eq!(calls, 1);
        assert_eq!(report.executed, 2);
        assert_eq!(report.end, StepEnd::Yielded);
        assert_eq!(runtime.cursor(), Cursor(Some(28)));
        assert_eq!(runtime.pending_background(), None);
        assert!(runtime.flags().get(7));
        assert!(!runtime.failed());
        assert_eq!(
            slots.slots()[0].status,
            if allocation_fails { 1 } else { 2 }
        );
    }
    let mut runtime = ScriptRuntime::new(
        Script::parse(&data, 1024, 0)?,
        EventFlags::from_words([0; 256]),
        Cursor(Some(12)),
    );
    assert!(
        runtime
            .step_with_background(
                10,
                1.,
                false,
                || false,
                |_| Err(std::io::Error::other("source changed"))
            )
            .is_err()
    );
    assert_eq!(
        runtime.pending_background().map(|request| request.map),
        Some(303)
    );
    assert_eq!(runtime.executed(), 0);
    assert!(!runtime.flags().get(7));
    assert!(
        runtime
            .step_with_background(10, 1., false, || false, |_| unreachable!())
            .is_err()
    );
    Ok(())
}

#[test]
fn shared_runtime_retains_state_and_latches_partial_failure() -> std::io::Result<()> {
    let data: Vec<_> = [
        0x01445645u32,
        0,
        0,
        0x80000110,
        0x00010000,
        0x00000167,
        0x00130000,
        0x800000fe,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let mut runtime = ScriptRuntime::new(
        Script::parse(&data, 1024, 0)?,
        EventFlags::from_words([0; 256]),
        Cursor(Some(12)),
    );
    assert_eq!(
        runtime.step(10, 1., false, || true)?.end,
        StepEnd::Cancelled
    );
    assert_eq!(runtime.cursor(), Cursor(Some(12)));
    assert_eq!(
        runtime.step(1, 1., false, || false)?.end,
        StepEnd::BudgetExhausted
    );
    assert_eq!(runtime.cursor(), Cursor(Some(20)));
    assert_eq!(runtime.step(10, 1., false, || false)?.end, StepEnd::Yielded);
    assert_eq!(runtime.executed(), 2);
    assert_eq!(runtime.fade_colors(), [Some([0x80000000; 4]), None, None]);
    assert!(runtime.step(10, 1., false, || false).is_err());
    assert!(runtime.failed());
    assert_eq!(runtime.cursor(), Cursor(Some(32)));
    assert!(runtime.flags().get(0));
    assert!(runtime.step(10, 1., false, || false).is_err());
    assert_eq!(runtime.executed(), 2);
    assert_eq!(runtime.cursor(), Cursor(Some(32)));
    Ok(())
}
