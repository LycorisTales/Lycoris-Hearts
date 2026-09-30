use super::*;

fn record(script: u8, gate: u8) -> ExitRecord {
    ExitRecord {
        conditions: [ExitCondition {
            id: gate,
            operand: 0x0123_4567_89ab_cdef,
        }; 4],
        destination: 49,
        entrance: 3,
        exit_id: 1,
        script,
    }
}
fn contact(raw_exit: u8) -> ExitContact {
    ExitContact {
        normal_payload: u32::from(raw_exit) << 16,
        collision_attribute: 0x10,
        character: 9900,
        hero: 9900,
        request_busy: false,
    }
}
#[test]
fn authored_record_order_and_script_branch_keep_destination_staging() -> io::Result<()> {
    let selected = select_exit(&[record(108, 0x81), record(0, 0)], contact(1), |check| {
        Ok::<_, io::Error>(check.id == 0)
    })?
    .ok_or_else(|| io::Error::other("missing exit"))?;
    assert_eq!(selected.record_index, 1);
    assert_eq!(selected.action, ExitAction::RequestTravel);
    assert_eq!(
        selected.stage,
        Some(StageDestination {
            map: 49,
            entrance: 3,
            preload_only: false
        })
    );
    let script = select_exit(&[record(3, 0)], contact(1), |_| Ok::<_, io::Error>(true))?
        .ok_or_else(|| io::Error::other("missing script exit"))?;
    assert_eq!(script.action, ExitAction::RunMapScript(3));
    assert!(script.stage.is_some());
    Ok(())
}
#[test]
fn hero_only_preload_and_busy_gate_do_not_invoke_conditions() -> io::Result<()> {
    let mut calls = 0;
    let mut nonhero = contact(101);
    nonhero.character = 12;
    assert!(
        select_exit(&[record(3, 0)], nonhero, |_| {
            calls += 1;
            Ok::<_, io::Error>(true)
        })?
        .is_none()
    );
    let mut busy = contact(1);
    busy.request_busy = true;
    assert!(
        select_exit(&[record(3, 0)], busy, |_| {
            calls += 1;
            Ok::<_, io::Error>(true)
        })?
        .is_none()
    );
    assert_eq!(calls, 0);
    let hero = select_exit(&[record(3, 0)], contact(101), |_| Ok::<_, io::Error>(true))?
        .ok_or_else(|| io::Error::other("missing preload"))?;
    assert_eq!(hero.action, ExitAction::PreloadOnly);
    assert!(hero.stage.is_some_and(|stage| stage.preload_only));
    Ok(())
}
#[test]
fn disk_record_decode_preserves_conditions_and_packed_entrance() -> io::Result<()> {
    let mut bytes = vec![0; 0x80 + EXIT_RECORD_BYTES];
    bytes[..4].copy_from_slice(b"RBAD");
    bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&0x80u32.to_le_bytes());
    bytes[0x80..0x88].copy_from_slice(&0x0123_4567_89ab_cdefu64.to_le_bytes());
    bytes[0xa0] = 0x81;
    bytes[0xa4..0xa6].copy_from_slice(&(49u16 | (3 << 10)).to_le_bytes());
    bytes[0xa6] = 0xc1;
    bytes[0xa7] = 108;
    let rows = decode_exit_records(&bytes)?;
    assert_eq!(rows[0].destination, 49);
    assert_eq!(rows[0].entrance, 3);
    assert_eq!(rows[0].exit_id, 1);
    assert_eq!(rows[0].script, 108);
    assert_eq!(
        rows[0].conditions[0],
        ExitCondition {
            id: 0x81,
            operand: 0x0123_4567_89ab_cdef
        }
    );
    assert!(decode_exit_records(&bytes[..bytes.len() - 1]).is_err());
    Ok(())
}
