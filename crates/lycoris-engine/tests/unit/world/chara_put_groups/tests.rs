use super::*;
#[test]
fn partial_selection_scans_from_each_draw_and_full_counts_do_not_draw() {
    let group = Group {
        number: 7,
        attributes: 1,
        default_live: 2,
        flags: vec![10, 11, 12, 13],
    };
    let mut flags = EventFlags::from_words([0; 256]);
    let mut draws = 0;
    set(&group, 2, &mut flags, |n| {
        assert_eq!(n, 4);
        draws += 1;
        2
    });
    assert_eq!(draws, 2);
    assert!(flags.get(12) && flags.get(13));
    set(&group, 0, &mut flags, |_| panic!("clear must not draw"));
    set(&group, 4, &mut flags, |_| panic!("fill must not draw"));
    assert_eq!(live(&group, &flags), 4);
}
