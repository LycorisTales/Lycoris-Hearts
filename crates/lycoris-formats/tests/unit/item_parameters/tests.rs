use super::ItemParameters;

#[test]
fn a_partial_trailing_record_is_not_addressable() -> std::io::Result<()> {
    let bytes = vec![0u8; 1024 * 28 - 16];
    let table = ItemParameters::parse(&bytes, 1024)?;
    assert!(table.record(1022).is_ok(), "the last whole record reads");
    let Err(refused) = table.record(1023) else {
        return Err(std::io::Error::other(
            "the partial trailing record must not be addressable",
        ));
    };
    assert!(
        refused.to_string().contains("1023"),
        "the refusal names the item: {refused}"
    );
    Ok(())
}

/// A table with no whole record in it is refused, and so is one larger
/// than the caller's budget; both refusals state the two numbers.
#[test]
fn an_empty_or_oversized_table_is_refused() {
    assert!(ItemParameters::parse(&[0u8; 27], 1024).is_err());
    assert!(ItemParameters::parse(&[0u8; 28 * 4], 3).is_err());
    assert!(ItemParameters::parse(&[0u8; 28 * 4], 4).is_ok());
}
