use super::*;

#[test]
fn golden_hashes_round_trip_and_locate_the_first_differing_pictures() {
    let mut first = MovieHashes::default();
    let mut second = MovieHashes::default();
    for index in 0..150_u8 {
        first.push_picture(&[index; 12]);
        second.push_picture(&[if index == 100 { 0 } else { index }; 12]);
    }
    assert_eq!((first.pictures, first.rows.len()), (150, 3));
    let movies = BTreeMap::from([(5, first.clone())]);
    let parsed = parse_golden(&render_golden(&movies)).unwrap_or_default();
    assert_eq!(parsed, movies);

    assert_eq!(verdict(parsed.get(&5), &first), Ok(()));
    // Picture 100 lies in the second row of 64.
    assert_eq!(
        verdict(parsed.get(&5), &second),
        Err("pictures 64..128 differ".to_owned())
    );
    let mut short = first.clone();
    short.pictures -= 1;
    assert!(verdict(Some(&first), &short).is_err());
    assert!(verdict(None, &first).is_err());
    // A row out of sequence.
    assert!(parse_golden("5 64 0123\n").is_err());
}
