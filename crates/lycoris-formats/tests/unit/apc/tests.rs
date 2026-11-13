use super::*;

fn parameter(index: u8) -> [u8; 0x3C] {
    let mut data = [0u8; 0x3C];
    data[..4].copy_from_slice(&[index, 0xA7, 0x81, 7]);
    for (at, word) in [
        (4, 4001u16),
        (6, 90),
        (8, 0xFFFF),
        (10, 45),
        (12, 0xFFFF),
        (0x18, 0x1234),
        (0x1A, 0xFFFE),
    ] {
        data[at..at + 2].copy_from_slice(&word.to_le_bytes());
    }
    data[14] = 8;
    data[15] = 5;
    data[0x10..0x14].copy_from_slice(&1.3f32.to_le_bytes());
    data[0x14..0x18].copy_from_slice(&0.75f32.to_le_bytes());
    for (index, (id, value)) in [
        (0u32, 123u32),
        (u32::MAX, 456),
        (0x1027, 1.5f32.to_bits()),
        (0x2FFF, 0x8765_4321),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 0x1C + index * 8;
        data[at..at + 4].copy_from_slice(&id.to_le_bytes());
        data[at + 4..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    data
}

fn set(id: u16, parameters: &[[u8; 0x3C]]) -> Vec<u8> {
    let mut data = vec![0u8; 16];
    data[..2].copy_from_slice(&id.to_le_bytes());
    data[2] = parameters.len() as u8;
    data[3] = 5;
    data[4..6].copy_from_slice(&0xFFFFu16.to_le_bytes());
    data[6] = 3;
    data[7] = 4;
    data[8..10].copy_from_slice(&0x4321u16.to_le_bytes());
    data[10] = 2;
    for record in parameters {
        data.extend_from_slice(record);
    }
    data
}

fn group(keys: [u8; 3], set_end: u8, compe: u8, marker: u8, sets: &[Vec<u8>]) -> Vec<u8> {
    let mut data = vec![0u8; 12];
    data[..3].copy_from_slice(&keys);
    data[3] = set_end;
    data[4] = compe;
    data[5..10].copy_from_slice(&[marker, 2, 3, 4, 5]);
    let table_size = usize::from(compe) * (usize::from(compe) + 1);
    for index in 0..table_size {
        data.push(index as u8);
    }
    data.resize((data.len() + 3) & !3, 0xD3);
    for set in sets {
        data.extend_from_slice(set);
    }
    let size = data.len() as u16;
    data[10..12].copy_from_slice(&size.to_le_bytes());
    data
}

fn file(groups: &[Vec<u8>]) -> Vec<u8> {
    let mut data = vec![0xA3u8; 0x40];
    data[..4].copy_from_slice(b"0CPA");
    data[4..8].copy_from_slice(&0x0002_0A17u32.to_le_bytes());
    data[8..10].copy_from_slice(&(groups.len() as u16).to_le_bytes());
    // Header words +0x0C/+0x10 are authored file-relative callback pointers,
    // rather than reserved bytes. This fixture has neither callback record.
    data[0x0c..0x14].fill(0);
    for group in groups {
        data.extend_from_slice(group);
    }
    data
}

fn one_file() -> Vec<u8> {
    file(&[group([4, 0, 0], 3, 0, 1, &[set(2, &[parameter(0)])])])
}

#[test]
fn reads_little_endian_fields_sentinels_holes_and_declared_parameter_indices() -> io::Result<()> {
    let data = file(&[group(
        [4, 8, 9],
        5,
        2,
        1,
        &[set(2, &[parameter(1), parameter(0)]), set(4, &[])],
    )]);
    let parsed = ApcFile::parse(&data, ApcLimits::default())?;
    assert_eq!(
        parsed.version, 0x0002_0A17,
        "version flags in the low byte are retained"
    );
    assert_eq!(
        parsed.counts(),
        ApcCounts {
            groups: 1,
            sets: 2,
            parameters: 2
        }
    );
    let group = &parsed.groups()[0];
    assert_eq!(
        (group.keys, group.first_set, group.set_end),
        ([4, 8, 9], 2, 5)
    );
    assert_eq!(group.combo_chain, [1, 2, 3, 4, 5]);
    assert_eq!(group.compe_frames(), &[0, 1, 2, 3, 4, 5]);
    assert!(group.set(1).is_none());
    assert!(group.set(3).is_none());
    assert!(group.set(5).is_none());
    let set = group
        .set(2)
        .ok_or_else(|| io::Error::other("fixture set missing"))?;
    assert_eq!(
        (
            set.element,
            set.value_04,
            set.attack_class,
            set.target_filter
        ),
        (5, 0xFFFF, 3, 4)
    );
    assert_eq!((set.value_08, set.value_0a), (0x4321, 2));
    let first = set
        .parameter(0)
        .ok_or_else(|| io::Error::other("fixture parameter missing"))?;
    assert_eq!(
        (
            first.index,
            first.value_01,
            first.flags,
            first.hit_effect_number
        ),
        (0, 0xA7, 0x81, 7)
    );
    assert_eq!(
        (
            first.hit_effect_character,
            first.direction_degrees,
            first.reach
        ),
        (4001, 90, 0xFFFF)
    );
    assert_eq!(
        (first.angle_degrees, first.rehit_lock_frames, first.value_0e),
        (45, 0xFFFF, 8)
    );
    assert_eq!(
        (first.damage_type, first.value_10, first.power),
        (5, 1.3, 0.75)
    );
    assert_eq!((first.value_18, first.value_1a), (0x1234, 0xFFFE));
    assert_eq!(first.add_effects[0], ApcAddEffect { id: 0, value: 123 });
    assert_eq!(
        first.add_effects[1],
        ApcAddEffect {
            id: u32::MAX,
            value: 456
        }
    );
    let effects: Vec<_> = first.active_effects().copied().collect();
    assert_eq!(
        effects,
        [
            ApcAddEffect {
                id: 0x1027,
                value: 1.5f32.to_bits()
            },
            ApcAddEffect {
                id: 0x2FFF,
                value: 0x8765_4321
            }
        ]
    );
    assert_eq!(set.parameter(1).map(|parameter| parameter.index), Some(1));
    assert!(set.parameter(2).is_none());
    assert!(group.set(4).is_some_and(|set| set.parameters().is_empty()));
    Ok(())
}

#[test]
fn rejects_non_finite_float_words_and_each_resource_budget() {
    let data = one_file();
    for offset in [0x10usize, 0x14] {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut malformed = data.clone();
            let at = 0x5C + offset;
            malformed[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(ApcFile::parse(&malformed, ApcLimits::default()).is_err());
        }
    }
    for limits in [
        ApcLimits {
            groups: 0,
            sets: 1,
            parameters: 1,
        },
        ApcLimits {
            groups: 1,
            sets: 0,
            parameters: 1,
        },
        ApcLimits {
            groups: 1,
            sets: 1,
            parameters: 0,
        },
    ] {
        assert!(ApcFile::parse(&data, limits).is_err());
    }
    assert!(
        ApcFile::parse(
            &data,
            ApcLimits {
                groups: 1,
                sets: 1,
                parameters: 1
            }
        )
        .is_ok()
    );
}
