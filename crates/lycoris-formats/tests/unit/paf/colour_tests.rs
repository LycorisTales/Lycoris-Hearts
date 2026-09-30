use super::*;

fn command(field: Field, kind: CommandKind, colours: &[[u8; 4]]) -> Command {
    Command {
        slot: if field == Field::Colour { 7 } else { 10 },
        field,
        kind,
        operand: colours.iter().flatten().copied().collect(),
    }
}

#[test]
fn relative_colour_uses_signed_deltas_and_saturates_each_channel() {
    for kind in [CommandKind::Relative(2), CommandKind::Relative(3)] {
        let mut primitive = Primitive {
            colours: Some([u32::from_le_bytes([0, 1, 254, 255]); 4]),
            ..Default::default()
        };
        apply_command(
            &mut primitive,
            &command(Field::Colour, kind, &[[255, 254, 2, 1]]),
            [0, 0],
        );
        assert_eq!(
            primitive.colours,
            Some([u32::from_le_bytes([0, 0, 255, 255]); 4])
        );

        apply_command(
            &mut primitive,
            &command(Field::Colour, kind, &[[127, 128, 128, 255]]),
            [0, 0],
        );
        assert_eq!(
            primitive.colours,
            Some([u32::from_le_bytes([127, 0, 127, 254]); 4])
        );
    }
}

#[test]
fn corner_colour_deltas_keep_the_four_corners_independent() {
    let original = [
        [8, 19, 250, 7],
        [240, 7, 4, 128],
        [128, 128, 128, 128],
        [255; 4],
    ];
    let mut primitive = Primitive {
        colours: Some(original.map(u32::from_le_bytes)),
        ..Default::default()
    };
    apply_command(
        &mut primitive,
        &command(
            Field::CornerColours,
            CommandKind::Relative(2),
            &[
                [246, 5, 8, 248],
                [20, 245, 2, 128],
                [128, 127, 255, 1],
                [1, 127, 0, 128],
            ],
        ),
        [0, 0],
    );
    assert_eq!(
        primitive.colours,
        Some(
            [
                [0, 24, 255, 0],
                [255, 0, 6, 0],
                [0, 255, 127, 129],
                [255, 255, 255, 127],
            ]
            .map(u32::from_le_bytes)
        )
    );
}

#[test]
fn absolute_colour_preserves_unsigned_channels_above_neutral() {
    let values = [
        [255, 254, 253, 252],
        [251, 250, 249, 248],
        [0, 127, 128, 255],
        [1, 2, 3, 4],
    ];
    let mut primitive = Primitive::default();
    apply_command(
        &mut primitive,
        &command(Field::CornerColours, CommandKind::Absolute, &values),
        [0, 0],
    );
    assert_eq!(primitive.colours, Some(values.map(u32::from_le_bytes)));
    apply_command(
        &mut primitive,
        &command(Field::Colour, CommandKind::Absolute, &[[255; 4]]),
        [0, 0],
    );
    assert_eq!(primitive.colours, Some([u32::MAX; 4]));
}

#[test]
fn an_already_faded_corner_does_not_reappear_on_later_alpha_steps() {
    let mut primitive = Primitive {
        colours: Some([u32::from_le_bytes([12, 34, 56, 7]); 4]),
        ..Default::default()
    };
    let step = command(Field::Colour, CommandKind::Relative(2), &[[0, 0, 0, 253]]);
    for expected_alpha in [4, 1, 0, 0, 0] {
        apply_command(&mut primitive, &step, [0, 0]);
        assert_eq!(
            primitive.colours,
            Some([u32::from_le_bytes([12, 34, 56, expected_alpha]); 4])
        );
    }
}
