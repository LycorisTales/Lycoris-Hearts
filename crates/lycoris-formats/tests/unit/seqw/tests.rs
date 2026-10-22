use super::*;

#[test]
fn prepared_map_archive_distinguishes_absent_invalid_and_bounded_member_nine() {
    let mut absent = b"Kods".to_vec();
    absent.extend_from_slice(&1u32.to_le_bytes());
    absent.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        map_bank_from_archive(&absent, 4).unwrap(),
        MapSlot::Absent
    ));

    // Native member9 is an internal pointer. A missing sentinel is not an
    // invalid present body, and direct SEQW bodies still obey the byte budget.
    let mut archive = b"Kods".to_vec();
    archive.extend_from_slice(&10u32.to_le_bytes());
    for slot in 0..10 {
        archive.extend_from_slice(&if slot == 9 { 0u32 } else { u32::MAX }.to_le_bytes());
    }
    archive.extend_from_slice(b"SEQWsource");
    let original = archive.clone();
    let MapSlot::Bank(body) = map_bank_from_archive(&archive, 10).unwrap() else {
        panic!("present member9 must return its source body");
    };
    assert_eq!(body, b"SEQWsource");
    assert_eq!(
        archive, original,
        "preparation never rewrites source addresses"
    );
    assert_eq!(
        map_bank_from_archive(&archive, 9).unwrap_err().kind(),
        io::ErrorKind::OutOfMemory
    );
    archive[48..52].copy_from_slice(b"oops");
    assert!(matches!(
        map_bank_from_archive(&archive, 10).unwrap(),
        MapSlot::NotABank
    ));
    archive[44..48].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        map_bank_from_archive(&archive, 10).unwrap(),
        MapSlot::Absent
    ));
}
