use super::*;
use lycoris_formats::rlf::Group;

fn group(flags: u16, id: u8) -> Group<'static> {
    Group {
        offset: 0,
        flags,
        id,
        header: &[],
        triangles: &[],
        edges: &[],
    }
}

#[test]
fn the_first_matching_header_wins_over_a_duplicate() {
    let groups = [group(1, 0x5a), group(0x8000, 0x5a), group(0, 0x5a)];
    assert_eq!(group_header_index(&groups, 0, 0x5a), Some(1));
}

#[test]
fn the_kind_compares_only_the_low_two_bits() {
    let groups = [group(4, 0x5b), group(0, 0x5b)];
    assert_eq!(group_header_index(&groups, 0, 0x5b), Some(0));
    // A kind with bit 2 set never matches the masked flags.
    assert_eq!(group_header_index(&groups, 4, 0x5b), None);
}

#[test]
fn the_id_byte_must_match() {
    let groups = [group(0, 0x5c), group(0, 0x5d)];
    assert_eq!(group_header_index(&groups, 0, 0x5d), Some(1));
    assert_eq!(group_header_index(&groups, 1, 0x5d), None);
}

#[test]
fn an_absent_group_gives_none() {
    assert_eq!(group_header_index(&[], 0, 0x5a), None);
    assert_eq!(group_header_index(&[group(2, 0x5a)], 0, 0x5a), None);
}
