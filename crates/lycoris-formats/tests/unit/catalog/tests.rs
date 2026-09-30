use super::*;

#[test]
fn the_group_table_matches_the_datacenter_reader() {
    for band in bands(GameBuild::Usa) {
        for id in [band.first_id, band.last_id] {
            let location = crate::datacenter::entity_lookup(id);
            assert_eq!(
                location.map(|location| location.disk.0),
                Some(band.base + id - band.bias)
            );
        }
        assert!(crate::datacenter::entity_lookup(band.first_id - 1).is_none());
        assert!(crate::datacenter::entity_lookup(band.last_id + 1).is_none());
    }
}
