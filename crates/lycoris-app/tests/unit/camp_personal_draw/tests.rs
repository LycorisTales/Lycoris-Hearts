use super::*;

#[test]
fn technique_rows_preserve_native_holes_and_running_capacity_clip() -> io::Result<()> {
    let costs = [1, 1, 2, 2, 3, 3, 3, 4, 4, 4, 0, 0];
    let (holes, total) = admitted_attack_slots(Some([0, 15, 3, 15, 0]), &costs, 9)?;
    assert_eq!(holes, [0, 15, 3, 15, 0]);
    assert_eq!(total, 4);
    let configured = [0, 3, 0, 3, 15];
    let (clipped, total) = admitted_attack_slots(Some(configured), &costs, 2)?;
    assert_eq!(
        clipped,
        [0, 15, 15, 15, 15],
        "3FCF94 retains rejected costs in the requested prefix, so the later cheap slot cannot bypass clipping"
    );
    assert_eq!(
        total, 1,
        "3FCFD4 and display3FE258..268 sum only admitted rows; requested cost6 is not displayed used AP"
    );
    assert_eq!(
        admitted_attack_slots(Some(configured), &costs, 6)?,
        (configured, 6),
        "restoring capacity preserves the configured slots and their original positions"
    );
    Ok(())
}
