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
