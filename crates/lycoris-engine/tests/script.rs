use lycoris_engine::script::{Cursor, EntryDiagnostic, StepEnd, entry, step};
use lycoris_formats::evd::{MarkerWalkEnd, Script};

fn bytes(commands: &[u32]) -> Vec<u8> {
    [0x01445645u32, 0, 0]
        .into_iter()
        .chain(commands.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect()
}

#[test]
fn engine_return_codes_preserve_cursor_rules() -> std::io::Result<()> {
    let data = bytes(&[0x00000110, 0, 0x000000ff, 0]);
    let script = Script::parse(&data, 1024, 0)?;
    for (status, expected) in [(-1, 20), (0, 20), (1, 16), (3, 16)] {
        let mut cursor = Cursor(Some(12));
        let report = step(
            &script,
            &mut cursor,
            4,
            || false,
            |instruction, state| {
                assert_eq!(instruction.offset, 12);
                assert_eq!(state.0, Some(16));
                Ok(status)
            },
        )?;
        assert_eq!(report.end, StepEnd::Yielded);
        assert_eq!(report.executed, 1);
        assert_eq!(cursor.0, Some(expected));
    }
    let mut cursor = Cursor(Some(12));
    let mut visits = Vec::new();
    let report = step(
        &script,
        &mut cursor,
        4,
        || false,
        |instruction, state| {
            visits.push(instruction.offset);
            if instruction.offset == 12 {
                state.0 = Some(20);
                Ok(2)
            } else {
                Ok(1)
            }
        },
    )?;
    assert_eq!(visits, [12, 20]);
    assert_eq!(report.executed, 2);
    assert_eq!(cursor.0, Some(24));
    // Ordinary advancement uses the handler-modified cursor, not original PC.
    let mut cursor = Cursor(Some(12));
    step(
        &script,
        &mut cursor,
        1,
        || false,
        |_, state| {
            state.0 = Some(20);
            Ok(0)
        },
    )?;
    assert_eq!(cursor.0, Some(24));
    Ok(())
}

#[test]
fn high_opcodes_null_and_host_boundaries_are_explicit() -> std::io::Result<()> {
    let data = bytes(&[0x8000fff0, 0x800000ff]);
    let script = Script::parse(&data, 1024, 0)?;
    let mut cursor = Cursor(Some(12));
    let report = step(
        &script,
        &mut cursor,
        4,
        || false,
        |instruction, state| {
            if instruction.offset == 16 {
                state.0 = None;
            }
            Ok(0)
        },
    )?;
    assert_eq!((report.executed, report.end), (2, StepEnd::Stopped));
    assert_eq!(
        step(&script, &mut cursor, 0, || false, |_, _| unreachable!())?.end,
        StepEnd::Stopped
    );
    cursor.0 = Some(12);
    let report = step(
        &script,
        &mut cursor,
        3,
        || false,
        |_, state| {
            state.0 = Some(12);
            Ok(2)
        },
    )?;
    assert_eq!((report.executed, report.end), (3, StepEnd::BudgetExhausted));
    assert_eq!(cursor.0, Some(12));
    assert_eq!(
        step(&script, &mut cursor, 3, || true, |_, _| unreachable!())?.end,
        StepEnd::Cancelled
    );
    assert_eq!(cursor.0, Some(12));
    let error = step(
        &script,
        &mut cursor,
        3,
        || false,
        |_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "unimplemented",
            ))
        },
    )
    .err()
    .ok_or_else(|| std::io::Error::other("expected handler failure"))?;
    assert!(error.to_string().contains("byte 0xc opcode 0xf0"));
    assert_eq!(cursor.0, Some(16));
    Ok(())
}

#[test]
fn entry_resolution_reports_the_marker_walk() -> std::io::Result<()> {
    fn f0(kind: u32, value: u32) -> u32 {
        (kind << 28) | (value << 8) | 0xf0
    }
    // Commands at bytes 12/16/20, marker table at word 6, entries 3,4,5.
    let words = [
        0x0144_5645u32,
        0,
        6,
        f0(2, 0),
        f0(2, 2500),
        f0(7, 0),
        3,
        3,
        4,
        5,
    ];
    let data: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let script = Script::parse(&data, 1024, 8)?;

    // The 0.0 that 41 of the 43 call sites pass: no walk, no diagnostic.
    let resolved = entry(&script, 0.)?;
    assert_eq!(resolved.cursor, Cursor(Some(12)));
    assert_eq!(resolved.diagnostic, None);
    assert_eq!(resolved.walk.end, MarkerWalkEnd::NotWalked);

    // ActRun's whole schedule percent resumes after the last covered marker.
    let resolved = entry(&script, 25.)?;
    assert_eq!(resolved.cursor, Cursor(Some(20)));
    assert_eq!(resolved.diagnostic, None);
    assert_eq!(resolved.walk.matched.map(|marker| marker.index), Some(1));

    // Between the two markers: the 25% marker stops the walk and the 0% one
    // behind it is the entry, so the cursor resumes just past it.
    let resolved = entry(&script, 10.)?;
    assert_eq!(resolved.cursor, Cursor(Some(16)));
    assert_eq!(resolved.walk.matched.map(|marker| marker.index), Some(0));
    assert_eq!(resolved.diagnostic, None);

    // Below every marker: the engine silently restarts at the payload start,
    // and the diagnostic names the entry that stopped the walk.
    let resolved = entry(&script, -5.)?;
    assert_eq!(resolved.cursor, Cursor(Some(12)));
    match resolved.diagnostic {
        Some(EntryDiagnostic::NoMarkerAtOrBelow {
            schedule_percent,
            markers_examined,
            stopped_at,
        }) => {
            assert_eq!((schedule_percent, markers_examined), (-5., 1));
            assert_eq!(
                stopped_at.map(|marker| marker.percent_hundredths()),
                Some(0)
            );
        }
        other => {
            return Err(std::io::Error::other(format!(
                "expected a diagnostic: {other:?}"
            )));
        }
    }

    // A script with no marker table at all reports the same way, with nothing
    // to name, and the cursor is still a valid step entry.
    let bare: Vec<u8> = [0x0144_5645u32, 0, 0, 0x8000_00ff]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let script = Script::parse(&bare, 1024, 8)?;
    let resolved = entry(&script, 100.)?;
    assert_eq!(resolved.cursor, Cursor(Some(12)));
    assert!(matches!(
        resolved.diagnostic,
        Some(EntryDiagnostic::NoMarkerAtOrBelow {
            stopped_at: None,
            ..
        })
    ));
    assert_eq!(script.instruction(12)?.opcode(), 0xff);
    Ok(())
}
