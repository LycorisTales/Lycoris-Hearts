use super::*;

#[test]
fn cursor_object_converts_the_complete_scaled_float_height_and_refuses_nonfinite() {
    let mut primitive = Primitive {
        position: Some([0, 0]),
        size: Some([7, 3]),
        scale: Some([1.0, 0.5]),
        ..Primitive::default()
    };
    let object = CursorObject::from_primitive(&primitive, [0, 0]).unwrap();
    assert_eq!(object.float_target(), [0.0, -3.5]);
    assert_eq!(object.target(), Some([0, -3]));
    let object = CursorObject::from_primitive(&primitive, [0, 5]).unwrap();
    assert_eq!(object.float_target(), [0.0, 1.5]);
    assert_eq!(object.target(), Some([0, 1]));
    primitive.position = Some([i16::MAX, i16::MIN]);
    assert_eq!(
        CursorObject::from_primitive(&primitive, [1, -1])
            .unwrap()
            .position,
        [i16::MIN, i16::MAX],
        "native parent/displacement addition stores wrapping halfwords"
    );
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
        primitive.scale = Some([1.0, invalid]);
        assert!(CursorObject::from_primitive(&primitive, [0, 0]).is_none());
    }
    primitive.scale = Some([f32::NAN, 1.0]);
    assert!(CursorObject::from_primitive(&primitive, [0, 0]).is_none());
    primitive.scale = Some([1.0; 2]);
    primitive.position = None;
    assert!(CursorObject::from_primitive(&primitive, [0, 0]).is_none());
    primitive.position = Some([0; 2]);
    primitive.size = None;
    assert!(CursorObject::from_primitive(&primitive, [0, 0]).is_none());
}

fn relative_track(primitives: u16, delta: [i16; 2]) -> Paf {
    let operand: Vec<_> = delta.into_iter().flat_map(i16::to_le_bytes).collect();
    Paf {
        offset: 0,
        attribute: 0,
        unknown: 0,
        duration: 9,
        primitive_count: primitives,
        last_block_words: 0,
        blocks: (1..=8)
            .map(|timestamp| paf::FrameBlock {
                offset: 0,
                timestamp,
                record_count: primitives,
                back_words: 0,
                forward_words: 0,
                records: (0..primitives)
                    .map(|primitive| paf::Record {
                        offset: 0,
                        primitive,
                        unknown: 0,
                        mask: 0x20,
                        commands: vec![paf::Command {
                            slot: 2,
                            field: paf::Field::Position,
                            kind: paf::CommandKind::Relative(2),
                            operand: operand.clone(),
                        }],
                        bytes: 12,
                    })
                    .collect(),
                consumed: 12 + usize::from(primitives) * 12,
            })
            .collect(),
        end: 0,
    }
}

#[test]
fn initialized_relative_tracks_require_complete_uniform_source_and_wrap_each_key() {
    assert_eq!(
        Primitive::default().position,
        None,
        "global defaults stay absent"
    );
    let mut layout = CampCursorLayout {
        members: BTreeMap::from([(216, Arc::new(relative_track(10, [10000, -10000])))]),
        aliases: Vec::new(),
        source_digest: [0; 32],
    };
    assert_eq!(layout.relative_displacement(216, 0.0), Some([0, 0]));
    assert_eq!(layout.relative_displacement(216, 0.75), Some([0, 0]));
    assert_eq!(
        layout.relative_displacement(216, 1.0),
        Some([10000, -10000])
    );
    assert_eq!(
        layout.relative_displacement(216, 8.0),
        Some([14464, -14464])
    );
    assert_eq!(
        layout.relative_displacement(216, 100.0),
        Some([14464, -14464])
    );
    assert_eq!(layout.relative_displacement(218, 0.0), None);
    assert_eq!(layout.relative_displacement(1, 0.0), None);
    for clock in [-1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(layout.relative_displacement(216, clock), None);
    }
    let member = Arc::make_mut(layout.members.get_mut(&216).unwrap());
    member.blocks[7].records[9].commands[0].kind = paf::CommandKind::Absolute;
    assert_eq!(
        layout.relative_displacement(216, 0.0),
        None,
        "unreached malformed keys still refuse source admission"
    );
    layout
        .members
        .insert(216, Arc::new(relative_track(10, [1, 2])));
    Arc::make_mut(layout.members.get_mut(&216).unwrap())
        .blocks
        .pop();
    assert_eq!(
        layout.relative_displacement(216, 0.0),
        None,
        "truncated source is not zero displacement"
    );
    layout
        .members
        .insert(216, Arc::new(relative_track(10, [1, 2])));
    Arc::make_mut(layout.members.get_mut(&216).unwrap()).blocks[0].records[1].commands[0].operand
        [0] = 2;
    assert_eq!(
        layout.relative_displacement(216, 0.0),
        None,
        "primitive0 cannot project a nonuniform track"
    );
}
