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

#[test]
fn empty_technique_slot_reads_every_cost_as_ff() {
    // CCampTecListWindow::Update USA3FC5B4..3FC5D8: a null record (empty
    // slot) or an id from 12 on reads 0xFF; slot 10 at 0xFF hides Volty.
    let technique = lycoris_formats::camp_technique::TechniqueData {
        weapon_selector: 0,
        defaults: [0; 5],
        costs: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
        rmf: Vec::new(),
    };
    assert_eq!(technique_cost(Some(&technique), 0), 1);
    assert_eq!(technique_cost(Some(&technique), 10), 11);
    assert_eq!(technique_cost(Some(&technique), 12), 0xff);
    for id in [0, 10, 11] {
        assert_eq!(technique_cost(None, id), 0xff);
    }
}
