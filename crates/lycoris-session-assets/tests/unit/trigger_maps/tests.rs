use super::*;

#[test]
fn the_checked_in_table_parses_completely() {
    let table = table();
    assert!(table.format_ok, "first line is not {TABLE_FORMAT}");
    assert!(
        table.skipped.is_empty(),
        "unparsed rows: {:?}",
        table.skipped
    );

    assert_eq!(table.len(), 421);
    assert_eq!(table.resolved(), 335);
    assert_eq!(table.without_own_map(), 193);
}
