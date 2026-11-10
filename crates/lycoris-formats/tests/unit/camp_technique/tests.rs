use super::*;
#[test]
fn rejects_zero_stride_and_truncated_records() {
    let mut data = vec![0; 40];
    data[..4].copy_from_slice(b"0FDC");
    data[8] = 1;
    assert!(
        TechniqueData::parse(&data, 1, 0, 1)
            .is_err_and(|error| error.to_string().contains("stride"))
    );
    data[38..40].copy_from_slice(&80u16.to_le_bytes());
    assert!(
        TechniqueData::parse(&data, 1, 0, 1)
            .is_err_and(|error| error.to_string().contains("exceeds"))
    );
    assert!(
        TechniqueData::parse(&data[..25], 1, 0, 1)
            .is_err_and(|error| error.to_string().contains("truncated"))
    );
}

/// CCampOtherData::SetupTecData USA31BDC8..31BEAC: a file with no matching
/// record leaves the slot empty and the caller carries on.
#[test]
fn no_matching_record_is_an_empty_slot() {
    let mut data = vec![0; 40];
    data[..4].copy_from_slice(b"0FDC");
    data[8] = 1;
    data[16..18].copy_from_slice(&2u16.to_le_bytes());
    data[38..40].copy_from_slice(&24u16.to_le_bytes());
    assert!(matches!(
        TechniqueData::parse_slot(&data, 1, 0, 1),
        Ok(None)
    ));
    assert!(TechniqueData::parse(&data, 1, 0, 1).is_err_and(|error| is_empty_slot(&error)));
}
